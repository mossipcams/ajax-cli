import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, screen, waitFor, act, within } from "@testing-library/react";
import { join } from "node:path";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";
import App from "./App";
import appSource from "./App.tsx?raw";
import appViewportSource from "./AppViewport.tsx?raw";
import workspaceStackSource from "./routes/WorkspaceStack.tsx?raw";
import cockpit from "@/fixtures/cockpit.json";
import taskDetail from "@/fixtures/task-detail.json";

const MOBILE_MEDIA =
  /@media \(max-width: 767px\), \(pointer: coarse\) and \(max-height: 500px\)\s*\{([\s\S]*?)\n\}/;

function taskTerminalStylesSection(stylesSource: string): string {
  const start = stylesSource.indexOf("/* TaskTerminal");
  const end = stylesSource.indexOf("/* TAILWIND THEME");
  if (start < 0 || end <= start) return "";
  return stylesSource.slice(start, end);
}

function taskTerminalMobileBlock(stylesSource: string): string {
  const tail = taskTerminalStylesSection(stylesSource);
  return tail.match(MOBILE_MEDIA)?.[1] ?? "";
}

function mobileMediaBlock(stylesSource: string): string {
  return stylesSource.match(MOBILE_MEDIA)?.[1] ?? "";
}

function loadStylesSource(): string {
  const testDir = (import.meta as ImportMeta & { dirname: string }).dirname;
  return readOrderedStylesSource(join(testDir, ".."));
}

globalThis.WebSocket = class {
  readyState = 1;
  close() {}
  addEventListener() {}
  send() {}
} as unknown as typeof WebSocket;

function setHash(hash: string) {
  window.location.hash = hash;
  window.dispatchEvent(new HashChangeEvent("hashchange"));
}

function jsonResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: () => Promise.resolve(JSON.stringify(body)),
  };
}

function installStandardFetch(
  extra?: (path: string, init?: RequestInit) => ReturnType<typeof jsonResponse> | Promise<ReturnType<typeof jsonResponse>> | null,
) {
  vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    const custom = extra?.(path, init);
    if (custom) return Promise.resolve(custom);
    if (path === "/api/cockpit") return Promise.resolve(jsonResponse(cockpit));
    if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
    if (path.startsWith("/api/tasks/")) return Promise.resolve(jsonResponse(taskDetail));
    if (path === "/api/operations") return Promise.resolve(jsonResponse({ ok: true }));
    return Promise.reject(new Error(`unexpected fetch: ${path}`));
  }));
}

function markDocumentHidden() {
  Object.defineProperty(document, "hidden", { configurable: true, value: true });
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
}

describe("App shell", () => {
  beforeEach(() => {
    window.location.hash = "";
    document.title = "";
    Object.defineProperty(document, "hidden", { configurable: true, value: false });
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    vi.stubGlobal("WebSocket", class {
      readyState = 1;
      close() {}
      addEventListener() {}
      send() {}
    });
    vi.stubGlobal("ResizeObserver", class {
      observe = vi.fn();
      disconnect = vi.fn();
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("renders the shared chrome, layout primitives, and default dashboard outlet", () => {
    const stylesSource = loadStylesSource();
    render(<App />);
    expect(screen.getByRole("heading", { name: "Ajax" })).toBeInTheDocument();
    expect(screen.getByTestId("connection-status")).toBeInTheDocument();
    expect(screen.getByTestId("update-banner")).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Mobile navigation" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "New" })).toBeInTheDocument();
    expect(screen.getByTestId("app-main")).toBeInTheDocument();
    expect(screen.getByTestId("route-scroll")).toBeInTheDocument();
    expect(screen.getByTestId("outlet-dashboard")).toBeInTheDocument();
    expect(screen.queryByTestId("outlet-settings")).not.toBeInTheDocument();
    expect(screen.getByTestId("app-viewport")).toBeInTheDocument();
    expect(screen.getByTestId("app-shell")).toBeInTheDocument();
    expect(appSource).not.toMatch(/initViewport/);
    expect(appViewportSource).toMatch(/useViewportBand/);
    expect(appSource).not.toMatch(/ajax-dashboard-open/);
    expect(stylesSource).toMatch(/--app-band-top:\s*var\(--app-top/);
    expect(stylesSource).toMatch(/--app-band-height:\s*var\(--app-height/);
    expect(appSource).not.toMatch(/--app-height|--app-top/);
  });

  it("syncs --app-height from the visual viewport on mount", () => {
    vi.stubGlobal("visualViewport", {
      height: 712,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    });
    document.documentElement.style.removeProperty("--app-height");
    render(<App />);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("712px");
  });

  it("live-dot, scroll chrome, cross-slide, xterm, keyboard band, and opaque chrome (#836 black box) CSS guards", () => {
    expect(appSource).toMatch(
      /is-live[\s\S]*connection === "connected"|connection === "connected"[\s\S]*is-live/,
    );
    const stylesSource = loadStylesSource();
    const routeScrollRule = stylesSource.match(/\[data-testid="route-scroll"\]\s*\{([^}]*)\}/)?.[1] ?? "";
    for (const re of [/scrollbar-width:\s*none/, /-ms-overflow-style:\s*none/] as const) expect(routeScrollRule).toMatch(re);
    for (const re of [
      /\.live-dot\s*\{[^}]*background:\s*var\(--ink-faint\)/,
      /\.live-dot\.is-live\s*\{[^}]*background:\s*var\(--accent\)/,
      /\[data-testid="route-scroll"\]::-webkit-scrollbar\s*\{[^}]*(?:display:\s*none|width:\s*0)/,
      /\.page-cross-slide-host\.page-cross-slide-host-idle\s*\{[^}]*display:\s*contents/,
      /\.page-cross-slide-pane\.page-cross-slide-pane-idle\s*\{[^}]*display:\s*contents/,
      /\.page-cross-slide-leaving\s*\{[^}]*will-change:\s*transform/,
      /\.page-cross-slide-entering\s*\{[^}]*will-change:\s*transform/,
      /\.terminal-host\s+\.xterm-scrollable-element\s*>\s*\.scrollbar\s*\{[^}]*display:\s*none\s*!important/,
    ]) expect(stylesSource).toMatch(re);
    expect(stylesSource).not.toMatch(/\.live-dot\.is-live\s*\{[^}]*animation:[^}]*pulse[^}]*infinite/);
    expect(stylesSource).not.toMatch(/\.page-cross-slide-pane\s*\{[^}]*will-change:\s*transform/);
    const keyboardRule =
      stylesSource.match(/html\.keyboard-open\s+\.app-viewport\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(keyboardRule).toMatch(/position:\s*fixed/);
    expect(keyboardRule).toMatch(/top:\s*var\(--app-top,\s*var\(--app-band-top,\s*0px\)\)/);
    expect(keyboardRule).toMatch(/height:\s*var\(--app-height,\s*var\(--app-band-height,\s*100dvh\)\)/);
    expect(keyboardRule).toMatch(/max-height:\s*var\(--app-height,\s*var\(--app-band-height,\s*100dvh\)\)/);
    expect(keyboardRule).not.toMatch(/bottom:\s*max/);
    expect(keyboardRule).not.toMatch(/bottom:\s*calc/);
    expect(workspaceStackSource).toMatch(/page-cross-slide-host-idle/);
    expect(workspaceStackSource).toMatch(/page-cross-slide-pane-idle/);
    const mobileBlock = mobileMediaBlock(stylesSource);
    for (const re of [
      /\[data-testid="route-scroll"\]:has\(\[data-outlet="task"\]\)\s*\{[^}]*padding-left:\s*0/,
      /\[data-testid="route-scroll"\]:has\(\[data-outlet="task"\]\)\s*\{[^}]*padding-right:\s*0/,
      /\[data-testid="route-scroll"\]:has\(\[data-outlet="task"\]\)\s*\{[^}]*display:\s*flex/,
      /\[data-testid="route-scroll"\]:has\(\[data-outlet="task"\]\)\s+\[data-outlet="task"\]\s*\{[^}]*flex:\s*1\s+1\s+0%/,
      /\[data-testid="route-scroll"\]:has\(\[data-outlet="task"\]\)\s+\.task-detail\s*\{[^}]*flex:\s*1\s+1\s+0%/,
      /html\.keyboard-open:not\(\.terminal-expanded\)\s+\.task-detail\s+\.terminal-panel:not\(\.is-expanded\)\s*\{[^}]*flex:\s*1\s+1\s+0%/,
    ]) expect(mobileBlock).toMatch(re);
    expect(mobileBlock).not.toMatch(
      /\[data-testid="route-scroll"\]:has\(\[data-outlet="task"\]\)\s+\.terminal-panel:not\(\.is-expanded\)\s*\{[^}]*flex:\s*1\s+1\s+0%/,
    );
    const cockpitChromeRule = stylesSource.match(/(?:^|\n)\.cockpit-chrome\s*\{([^}]*)\}/)?.[1] ?? "";
    const bottomNavRule = stylesSource.match(/(?:^|\n)\.bottom-nav\s*\{([^}]*)\}/)?.[1] ?? "";
    const currentPageRule =
      stylesSource.match(/\.bottom-nav button\[aria-current(?:="page")?\]\s*\{([^}]*)\}/)?.[1] ?? "";
    const panelRule = stylesSource.match(/\.result-panel\s*\{([^}]*)\}/)?.[1] ?? "";
    for (const rule of [cockpitChromeRule, bottomNavRule]) {
      expect(rule).not.toMatch(/(?:-webkit-)?backdrop-filter\s*:/);
      expect(rule).toMatch(/background:\s*var\(--paper\)/);
      expect(rule).not.toMatch(/color-mix/);
    }
    expect(stylesSource).toMatch(/\.bottom-nav button\[aria-current/);
    expect(currentPageRule).toMatch(/background:\s*var\(--paper-raised\)/);
    expect(currentPageRule).toMatch(/color:\s*var\(--ink\)/);
    expect(currentPageRule).not.toMatch(/var\(--accent/);
    expect(panelRule).toMatch(/bottom:\s*calc\(72px\s*\+\s*12px\)/);
    expect(panelRule).toMatch(/left:\s*50%/);
    expect(panelRule).toMatch(/transform:\s*translateX\(-50%\)/);
    expect(panelRule).not.toMatch(/top:\s*calc\(env\(safe-area-inset-top\)/);
    expect(stylesSource).toMatch(/\.result-actions\s*\{/);
    expect(stylesSource).toMatch(/\.result-actions\s+\.pill[\s\S]*?min-height:\s*44px/);
    const taskDetailRule =
      mobileBlock.match(/html\.keyboard-open:not\(\.terminal-expanded\)\s+\.task-detail\s*\{([^}]*)\}/)?.[1] ?? "";
    const stickyRule =
      mobileBlock.match(
        /\[data-testid="route-scroll"\]:has\(\[data-outlet="task"\]\)\s+\.task-detail\s+\.detail-header\s*\{([^}]*)\}/,
      )?.[1] ?? "";
    const keyboardWrapRule =
      taskTerminalMobileBlock(stylesSource).match(
        /html\.keyboard-open\s+\.terminal-panel:not\(\.is-expanded\)\s+\.terminal-interaction-wrap\s*\{([^}]*)\}/,
      )?.[1] ?? "";
    const expandedRule =
      taskTerminalStylesSection(stylesSource).match(
        /html\.terminal-expanded\s+\.terminal-panel\.is-expanded\s*\{([\s\S]*?)\n {2}\}/,
      )?.[1] ?? "";
    for (const re of [
      /html\.keyboard-open:not\(\.terminal-expanded\)\s+\.task-detail\s+\.detail-header,\s*html\.keyboard-open:not\(\.terminal-expanded\)\s+\.task-detail\s+\.interact-panel\s*\{[^}]*flex:\s*none/,
      /html\.keyboard-open:not\(\.terminal-expanded\)\s+\.task-detail\s*\{/,
    ]) expect(mobileBlock).toMatch(re);
    for (const re of [
      /html\.keyboard-open[^{]*\.task-detail\s+\.detail-header[^{]*\{[^}]*display:\s*none/,
      /html\.keyboard-open[^{]*\.task-detail\s+\.interact-panel[^{]*\{[^}]*display:\s*none/,
      /html\.keyboard-open\s+\.task-detail\s*\{[^}]*position:\s*fixed/,
    ]) expect(mobileBlock).not.toMatch(re);
    for (const re of [
      /html\.terminal-expanded\s+\.task-detail\s+\.detail-header[\s\S]*?pointer-events:\s*none/,
      /html\.terminal-expanded\s+\.task-detail\s+\.detail-header\s+\.detail-header-controls[\s\S]*?pointer-events:\s*auto/,
      /html\.terminal-expanded\s+\.task-detail\s+\.detail-header\s+\.back[\s\S]*?display:\s*none/,
      /html\.terminal-expanded\s+\.task-detail\s+\.detail-header\s+\.session-head-details\s*\{([^}]*)\}/,
      /html\.terminal-expanded\s+\.task-detail\s+\.interact-panel[\s\S]*?display:\s*none/,
      /html\.keyboard-open\s+\.cockpit-chrome[\s\S]*?display:\s*none/,
      /html\.keyboard-open\s+\.bottom-nav[\s\S]*?display:\s*none/,
    ]) expect(stylesSource).toMatch(re);
    expect(stylesSource).not.toMatch(
      /html\.terminal-expanded\s+\.task-detail\s+\.detail-header\s*\{[^}]*display:\s*none/,
    );
    for (const [block, re] of [
      [taskDetailRule, /padding-top:\s*env\(safe-area-inset-top\)/],
      [stickyRule, /position:\s*sticky/],
      [stickyRule, /top:\s*0/],
      [stickyRule, /z-index:\s*[1-9]\d*/],
      [stickyRule, /background:\s*var\(--paper\)/],
      [expandedRule, /top:\s*var\(--app-top/],
      [expandedRule, /height:\s*var\(--app-height,\s*var\(--app-band-height/],
      [expandedRule, /overflow:\s*hidden/],
      [keyboardWrapRule, /flex:\s*1\s+1\s+0%/],
      [keyboardWrapRule, /min-height:\s*0/],
      [taskDetailRule, /position:\s*fixed/],
      [taskDetailRule, /top:\s*var\(--app-top,\s*var\(--app-band-top,\s*0px\)\)/],
      [taskDetailRule, /height:\s*var\(--app-height,\s*var\(--app-band-height,\s*100dvh\)\)/],
      [taskDetailRule, /max-height:\s*var\(--app-height,\s*var\(--app-band-height,\s*100dvh\)\)/],
    ] as const) expect(block).toMatch(re);
    for (const [block, re] of [
      [expandedRule, /bottom:\s*max/],
      [expandedRule, /padding:\s*env\(safe-area-inset-top\)/],
      [keyboardWrapRule, /height:\s*min\(38vh/],
      [taskDetailRule, /bottom:\s*max/],
      [taskDetailRule, /bottom:\s*calc/],
    ] as const) expect(block).not.toMatch(re);
  });

  it("sets document title per route and never marks bottom-nav actions as current page", async () => {
    installStandardFetch();
    render(<App />);
    const trainNav = () => screen.getByRole("button", { name: "Local" });
    expect(document.title).toBe("Ajax");
    expect(trainNav()).not.toHaveAttribute("aria-current");
    setHash("#/settings");
    await waitFor(() => expect(document.title).toBe("Settings — Ajax"));
    await waitFor(() => expect(trainNav()).not.toHaveAttribute("aria-current"));
    setHash("#/t/web%2Ffix-login");
    await waitFor(() => expect(document.title).toBe("web/fix-login — Ajax"));
    setHash("#/t/web%2Ffix-login/diff");
    await waitFor(() => expect(document.title).toBe("web/fix-login diff — Ajax"));
    setHash("#/settings");
    expect(await screen.findByTestId("outlet-settings")).toBeInTheDocument();
    expect(screen.queryByTestId("outlet-dashboard")).not.toBeInTheDocument();
    setHash("#/t/web%2Ffix-login");
    expect(await screen.findByTestId("outlet-task")).toBeInTheDocument();
  });

  it("applies swipe enter-left when opening a task from the list", async () => {
    installStandardFetch();
    sessionStorage.clear();
    render(<App />);
    fireEvent.click(await screen.findByText("Fix login"));
    expect(await screen.findByTestId("outlet-task")).toHaveClass("ajax-swipe-enter-left");
  });

  it("does not apply swipe enter when opening settings from the header", async () => {
    sessionStorage.clear();
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    const outlet = await screen.findByTestId("outlet-settings");
    expect(outlet).not.toHaveClass("ajax-swipe-enter-left");
    expect(outlet).not.toHaveClass("ajax-swipe-enter-right");
  });

  it("resumes the task once when its route is entered, and re-resumes a different handle", async () => {
    let releaseResume!: (value: ReturnType<typeof jsonResponse>) => void;
    const resumePending = new Promise<ReturnType<typeof jsonResponse>>((resolve) => { releaseResume = resolve; });
    const operations: Array<{ task_handle: string; action: string }> = [];
    installStandardFetch((path, init) => {
      if (path === "/api/operations") {
        operations.push(JSON.parse(String(init?.body)));
        return operations.length === 1 ? resumePending : jsonResponse({ ok: true });
      }
      return null;
    });
    render(<App />);
    await waitFor(() => expect(operations).toHaveLength(0));
    setHash("#/t/web%2Ffix-login");
    await screen.findByTestId("outlet-task");
    releaseResume(jsonResponse({ ok: true }));
    await vi.waitFor(() =>
      expect(operations).toEqual([{ task_handle: "web/fix-login", action: "resume", request_id: expect.any(String) }]),
    );
    setHash("#/");
    setHash("#/t/web%2Fother");
    await vi.waitFor(() => expect(operations).toHaveLength(2));
    expect(operations[1]).toMatchObject({ task_handle: "web/other", action: "resume" });
    await screen.findByTestId("outlet-task");
  });

  it("ignores a stale detail response after switching tasks", async () => {
    let resolveFirstDetail!: (value: unknown) => void;
    const firstDetail = new Promise((resolve) => (resolveFirstDetail = resolve));
    installStandardFetch((path) => {
      if (path === "/api/tasks/web%2Ffix-login") return firstDetail;
      if (path === "/api/tasks/web%2Fother") {
        return jsonResponse({ ...taskDetail, qualified_handle: "web/other", title: "Other task" });
      }
      return null;
    });
    render(<App />);
    setHash("#/t/web%2Ffix-login");
    await waitFor(() => expect(true).toBe(true));
    setHash("#/t/web%2Fother");
    await screen.findByText("Other task");
    resolveFirstDetail(jsonResponse({ ...taskDetail, title: "STALE fix-login" }));
    await new Promise((resolve) => setTimeout(resolve, 0));
    await waitFor(() => expect(true).toBe(true));
    expect(screen.queryByText("STALE fix-login")).not.toBeInTheDocument();
    expect(screen.getByText("Other task")).toBeInTheDocument();
  });

  it("defers the version check until the browser is idle", async () => {
    let idleCb: (() => void) | null = null;
    vi.stubGlobal("requestIdleCallback", (cb: () => void) => { idleCb = cb; return 1; });
    const fetchMock = vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") return Promise.resolve(jsonResponse(cockpit));
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });
    vi.stubGlobal("fetch", fetchMock);
    render(<App />);
    const hitVersion = () => fetchMock.mock.calls.some(([path]) => String(path) === "/api/version");
    expect(hitVersion()).toBe(false);
    idleCb!();
    await vi.waitFor(() => expect(hitVersion()).toBe(true));
  });

  it("loads the cockpit on mount while hidden, but skips the background poll", async () => {
    vi.useFakeTimers();
    markDocumentHidden();
    let calls = 0;
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") { calls += 1; return Promise.resolve(jsonResponse(cockpit)); }
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "v1" }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    await vi.waitFor(() => expect(calls).toBe(1));
    await vi.advanceTimersByTimeAsync(120000);
    expect(calls).toBe(1);
  });

  it("retries a failed hidden PWA launch until the first cockpit projection loads", async () => {
    vi.useFakeTimers();
    markDocumentHidden();
    let cockpitCalls = 0;
    let releaseIntervalRetry: (() => void) | null = null;
    const fetchMock = vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        if (cockpitCalls === 1) return Promise.reject(new Error("network error"));
        return new Promise<Response>((resolve) => {
          releaseIntervalRetry = () => resolve(jsonResponse(cockpit) as Response);
        });
      }
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "v1" }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });
    vi.stubGlobal("fetch", fetchMock);
    render(<App />);
    let calls = 0;
    const count = () => fetchMock.mock.calls.filter(([path]) => String(path) === "/api/cockpit").length;
    await vi.waitFor(() => { calls = count(); expect(calls).toBe(1); });
    await vi.waitFor(() =>
      expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "backend unreachable"),
    );
    await vi.advanceTimersByTimeAsync(3000);
    await vi.waitFor(() => expect(count()).toBe(2));
    releaseIntervalRetry!();
    await vi.waitFor(() =>
      expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "connected"),
    );
    await vi.advanceTimersByTimeAsync(120000);
    expect(count()).toBe(2);
  });

  it("timed-out cockpit GET releases polling for recovery", async () => {
    vi.useFakeTimers();
    vi.spyOn(AbortSignal, "timeout").mockImplementation((ms: number) => {
      const controller = new AbortController();
      setTimeout(() => controller.abort(new DOMException("TimeoutError", "TimeoutError")), ms);
      return controller.signal;
    });
    let cockpitCalls = 0;
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        if (cockpitCalls === 1) {
          return new Promise<Response>((_resolve, reject) => {
            const signal = init?.signal;
            if (!signal) { reject(new Error("expected abort signal")); return; }
            const onAbort = () => reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
            if (signal.aborted) onAbort();
            else signal.addEventListener("abort", onAbort, { once: true });
          });
        }
        return Promise.resolve(jsonResponse(cockpit));
      }
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "v1" }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    await vi.waitFor(() => expect(cockpitCalls).toBe(1));
    await act(async () => { await vi.advanceTimersByTimeAsync(13_001); });
    await vi.waitFor(() => expect(cockpitCalls).toBe(2));
    await vi.waitFor(() =>
      expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "connected"),
    );
    expect(screen.queryByText(/backend unreachable|disconnected|stale session/)).toBeNull();
  });

  it.each([
    [
      "disconnected: HTTP 503",
      "backend unreachable",
      { ok: false, status: 503, text: () => Promise.resolve("Service Unavailable") },
    ],
    [
      "Sign-in expired. Tap to sign in.",
      "disconnected: HTTP 401",
      {
        ok: false,
        status: 401,
        text: () => Promise.resolve(JSON.stringify({ ok: false, error: "browser session required" })),
      },
    ],
  ] as const)("reports cockpit HTTP failures as %s", async (expected, absent, response) => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(response));
    render(<App />);
    expect(await screen.findByText(expected)).toBeInTheDocument();
    expect(screen.queryByText(absent)).toBeNull();
  });

  it.each([
    ["connected", "stale session", true] as const,
    ["stale session: HTTP 503", "connected", false] as const,
  ])("browser session renewal shows %s and not %s", async (expected, absent, recover) => {
    let cockpitCalls = 0;
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        if (recover && cockpitCalls > 1) return Promise.resolve(jsonResponse(cockpit));
        return Promise.resolve(jsonResponse({ ok: false, error: "browser session required" }, 401));
      }
      if (path === "/api/session") {
        return Promise.resolve(jsonResponse(recover ? { ok: true } : { ok: false, error: "renew failed" }, recover ? 200 : 503));
      }
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    expect(await screen.findByText(expected)).toBeInTheDocument();
    expect(screen.queryByText(absent)).toBeNull();
  });

  it("reports cockpit network failures as backend unreachable and recovers when Retry succeeds", async () => {
    let cockpitCalls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn((input: RequestInfo | URL) => {
        const path = String(input);
        if (path === "/api/cockpit") {
          cockpitCalls += 1;
          if (cockpitCalls === 1) return Promise.reject(new Error("Failed to fetch"));
          return Promise.resolve(jsonResponse(cockpit));
        }
        if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
        return Promise.reject(new Error(`unexpected fetch: ${path}`));
      }),
    );
    render(<App />);
    expect(await screen.findByText("backend unreachable: Failed to fetch")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() =>
      expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "connected"),
    );
    expect(screen.queryByText("backend unreachable")).toBeNull();
  });

  it("shows the sign-in prompt instead of backend unreachable on an auth-proxy redirect", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn((input: RequestInfo | URL) => {
        const path = String(input);
        if (path === "/api/cockpit") {
          return Promise.resolve({ type: "opaqueredirect", status: 0, ok: false } as Response);
        }
        if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
        return Promise.reject(new Error(`unexpected fetch: ${path}`));
      }),
    );
    render(<App />);
    await waitFor(() =>
      expect(screen.getByTestId("connection-status")).toHaveAttribute("data-state", "sign-in expired"),
    );
    expect(screen.getByRole("button", { name: "Sign-in expired. Tap to sign in." })).toBeInTheDocument();
    expect(screen.queryByText(/backend unreachable/)).toBeNull();
  });

  it("clears detail failure text after a later successful detail load", async () => {
    let detailCalls = 0;
    let resumeCalls = 0;
    let releaseCockpit!: (value: ReturnType<typeof jsonResponse>) => void;
    let releaseResume!: (value: ReturnType<typeof jsonResponse>) => void;
    const cockpitPending = new Promise<ReturnType<typeof jsonResponse>>((resolve) => { releaseCockpit = resolve; });
    const resumePending = new Promise<ReturnType<typeof jsonResponse>>((resolve) => { releaseResume = resolve; });
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") return cockpitPending;
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
      if (path === "/api/operations") {
        resumeCalls += 1;
        return resumeCalls === 1 ? resumePending : Promise.resolve(jsonResponse({ ok: true }));
      }
      if (path.startsWith("/api/tasks/")) {
        detailCalls += 1;
        if (detailCalls === 1) return Promise.resolve(jsonResponse({ error: "detail unavailable" }, 500));
        return Promise.resolve(jsonResponse(taskDetail));
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    setHash("#/t/web%2Ffix-login");
    expect(await screen.findByText("disconnected: detail unavailable")).toBeInTheDocument();
    releaseResume(jsonResponse({ ok: true }));
    releaseCockpit(jsonResponse(cockpit));
    setHash("#/");
    setHash("#/t/web%2Ffix-login");
    expect(await screen.findByText("connected")).toBeInTheDocument();
    expect(screen.queryByText("disconnected: detail unavailable")).toBeNull();
  });

  it("renders task-load-error when detail fetch rejects and Retry refetches", async () => {
    let detailCalls = 0;
    let allowDetailSuccess = false;
    vi.stubGlobal("fetch", vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") return Promise.resolve(jsonResponse(cockpit));
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "test" }));
      if (path.startsWith("/api/tasks/")) {
        detailCalls += 1;
        if (!allowDetailSuccess) {
          return Promise.resolve({ ok: false, status: 503, text: () => Promise.resolve("Service unavailable") });
        }
        return Promise.resolve(jsonResponse(taskDetail));
      }
      if (path === "/api/operations") return Promise.resolve(jsonResponse({ ok: false }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }));
    render(<App />);
    setHash("#/t/web%2Ffix-login");
    expect(await screen.findByTestId("task-load-error")).toBeInTheDocument();
    expect(screen.getByText(/Could not load this task —/)).toBeInTheDocument();
    const callsBeforeRetry = detailCalls;
    allowDetailSuccess = true;
    fireEvent.click(within(screen.getByTestId("task-load-error")).getByRole("button", { name: "Retry" }));
    await screen.findByText("Fix login");
    expect(detailCalls).toBe(callsBeforeRetry + 1);
  });
});