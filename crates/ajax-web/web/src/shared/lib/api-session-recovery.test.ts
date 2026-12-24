import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";

type FetchMock = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response> | Response;

function mockFetch(impl: FetchMock) {
  vi.stubGlobal("fetch", vi.fn(impl));
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

const validCockpit = {
  backend: { authority: "host-native", control_enabled: true },
  repos: { repos: [] },
  cards: [],
  inbox: { items: [] },
};

const cockpitUrl = "https://ajax.example/cockpit?x=1";
const ajaxHeaders = { "X-Requested-With": "XMLHttpRequest" };
const versionGetInit = {
  cache: "no-store",
  credentials: "same-origin",
  headers: ajaxHeaders,
  redirect: "manual",
  signal: expect.any(AbortSignal),
};

function expectCockpitReloadNavigation(navigatedUrl: string, expectedUrl: string = cockpitUrl) {
  const navigated = new URL(navigatedUrl);
  const expected = new URL(expectedUrl);
  expect(navigated.origin).toBe(expected.origin);
  expect(navigated.pathname).toBe(expected.pathname);
  expect(navigated.hash).toBe(expected.hash);
  const params = new URLSearchParams(navigated.search);
  expect(params.get("_r")).toMatch(/^\d+$/);
  params.delete("_r");
  expect(params.toString()).toBe(expected.searchParams.toString());
  expect(navigated.toString()).not.toBe(expected.toString());
}

async function withFakeTimers(run: () => Promise<void>) {
  vi.useFakeTimers();
  try {
    await run();
  } finally {
    vi.useRealTimers();
  }
}

describe("session-expiry recovery", () => {
  const locationDescriptor = Object.getOwnPropertyDescriptor(window, "location");
  let navigate: (url: string) => void;
  let api: typeof import("./api");

  beforeEach(() => {
    vi.resetModules();
    sessionStorage.clear();
    navigate = vi.fn();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { href: cockpitUrl, hash: "", replace: (url: string) => navigate(url) },
    });
  });

  afterEach(() => {
    if (locationDescriptor) Object.defineProperty(window, "location", locationDescriptor);
    vi.unstubAllGlobals();
  });

  async function loadApi() {
    api = await import("./api");
    return api;
  }

  const expiredFetch = () =>
    mockFetch((path) =>
      path === "/api/cockpit"
        ? Promise.resolve(new Response(null, { status: 401 }))
        : Promise.resolve(
            new Response(JSON.stringify({ error: "cloudflare access gone" }), {
              status: 503,
              headers: { "content-type": "application/json" },
            }),
          ),
    );

  it.each([
    ["renewal fails", () => expiredFetch()],
    [
      "retried request still 401",
      () =>
        mockFetch((path) => {
          if (path === "/api/session") return Promise.resolve(json({ ok: true }));
          return Promise.resolve(new Response(null, { status: 401 }));
        }),
    ],
  ] as const)("navigates once when %s", async (_label, setup) => {
    await loadApi();
    setup();
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).toHaveBeenCalledTimes(1);
    expectCockpitReloadNavigation(String(navigate.mock.calls[0][0]));
  });

  it("does not navigate again while the recovery guard is already set", async () => {
    await loadApi();
    sessionStorage.setItem("ajax.pwa.session-expiry-recovered", "1");
    expiredFetch();
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).not.toHaveBeenCalled();
  });

  it("keeps the guard after renewal alone and clears it after a protected success", async () => {
    const firstApi = await loadApi();
    expiredFetch();
    await expect(firstApi.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).toHaveBeenCalledTimes(1);
    mockFetch(() => Promise.resolve(new Response(JSON.stringify({ ok: true }), { status: 200 })));
    await firstApi.renewBrowserSession();
    expect(sessionStorage.getItem("ajax.pwa.session-expiry-recovered")).toBe("1");
    expiredFetch();
    await expect(firstApi.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).toHaveBeenCalledTimes(1);
    mockFetch(() => Promise.resolve(json(validCockpit)));
    await firstApi.fetchCockpit();
    expect(sessionStorage.getItem("ajax.pwa.session-expiry-recovered")).toBeNull();
    navigate = vi.fn();
    vi.resetModules();
    await loadApi();
    expiredFetch();
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["generic protected fetch rejection", () => mockFetch(() => Promise.reject(new TypeError("load failed")))],
    ["aborted protected fetch", () => mockFetch(() => Promise.reject(new DOMException("aborted", "AbortError")))],
  ] as const)("treats %s without navigating", async (_label, setup) => {
    await loadApi();
    setup();
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "network" });
    expect(navigate).not.toHaveBeenCalled();
    expect(sessionStorage.getItem("ajax.pwa.session-expiry-recovered")).toBeNull();
  });

  it("retries once after a resume-time network failure and resolves", async () => {
    await loadApi();
    let cockpitCalls = 0;
    mockFetch(() => {
      cockpitCalls += 1;
      return cockpitCalls === 1
        ? Promise.reject(new TypeError("Load failed"))
        : Promise.resolve(json(validCockpit));
    });
    const cockpit = await api.fetchCockpit();
    expect(cockpit.cards).toEqual([]);
    expect(cockpitCalls).toBe(2);
    expect(navigate).not.toHaveBeenCalled();
  });

  it("reports a network error without navigating when renewal fails on the network", async () => {
    await loadApi();
    mockFetch((path) =>
      path === "/api/session"
        ? Promise.reject(new TypeError("Load failed"))
        : Promise.resolve(new Response(null, { status: 401 })),
    );
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "network" });
    expect(navigate).not.toHaveBeenCalled();
    expect(sessionStorage.getItem("ajax.pwa.session-expiry-recovered")).toBeNull();
  });
  it("navigates once and rejects as auth-proxy when renewal hits an opaqueredirect", async () => {
    await loadApi();
    mockFetch((path) =>
      path === "/api/session"
        ? Promise.resolve({ type: "opaqueredirect", status: 0, ok: false, redirected: false } as Response)
        : Promise.resolve(new Response(null, { status: 401 })),
    );
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "auth-proxy" });
    expect(navigate).toHaveBeenCalledTimes(1);
    expectCockpitReloadNavigation(String(navigate.mock.calls[0][0]));
    expect(vi.mocked(fetch).mock.calls.filter(([path]) => String(path) === "/api/session")[0][1]).toMatchObject({ redirect: "manual" });
  });

  it("rejects a rejected renewal fetch as network without navigating", async () => {
    await loadApi();
    mockFetch(() => Promise.reject(new TypeError("Load failed")));
    await expect(api.renewBrowserSession()).rejects.toMatchObject({ kind: "network" });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(vi.mocked(fetch).mock.calls[0][1]).toMatchObject({ redirect: "manual" });
    expect(navigate).not.toHaveBeenCalled();
  });

  it("reports an edge auth-proxy redirect as auth-proxy without retrying or navigating", async () => {
    await loadApi();
    mockFetch(() =>
      Promise.resolve({ type: "opaqueredirect", status: 0, ok: false, redirected: false } as Response),
    );
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "auth-proxy" });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(vi.mocked(fetch).mock.calls[0][1]).toMatchObject({ redirect: "manual" });
    expect(navigate).not.toHaveBeenCalled();
  });

  it("does not retry a rejected POST", async () => {
    await loadApi();
    mockFetch(() => Promise.reject(new TypeError("Load failed")));
    await expect(
      api.postOperation({ task_handle: "web/x", action: "review", request_id: "r" }),
    ).rejects.toMatchObject({ kind: "network" });
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("recovers after a generic network outage without consuming the one-shot navigation", async () => {
    await loadApi();
    mockFetch(() => Promise.reject(new TypeError("load failed")));
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "network" });
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "network" });
    expect(navigate).not.toHaveBeenCalled();
    mockFetch(() => Promise.resolve(json(validCockpit)));
    const cockpit = await api.fetchCockpit();
    expect(cockpit.cards).toEqual([]);
    expect(navigate).not.toHaveBeenCalled();
  });

  it("recovers a login-page redirect via renewal and retry without navigating", async () => {
    await loadApi();
    let cockpitCalls = 0;
    mockFetch((path) => {
      if (path === "/api/session") return Promise.resolve(json({ ok: true }));
      cockpitCalls += 1;
      if (cockpitCalls === 1) {
        const loginPage = new Response("<html>cloudflare access</html>", {
          status: 200,
          headers: { "content-type": "text/html" },
        });
        Object.defineProperty(loginPage, "redirected", { value: true });
        return Promise.resolve(loginPage);
      }
      return Promise.resolve(json(validCockpit));
    });
    const cockpit = await api.fetchCockpit();
    expect(cockpit.cards).toEqual([]);
    expect(cockpitCalls).toBe(2);
    expect(navigate).not.toHaveBeenCalled();
  });

  it("clears the guard after successful reauthentication so a later expiry recovers again", async () => {
    await loadApi();
    expiredFetch();
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).toHaveBeenCalledTimes(1);
    mockFetch(() => Promise.resolve(json(validCockpit)));
    await api.fetchCockpit();
    expect(sessionStorage.getItem("ajax.pwa.session-expiry-recovered")).toBeNull();
    expiredFetch();
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).toHaveBeenCalledTimes(2);
  });

  it("leaves the guard set when a protected request fails with a non-success status", async () => {
    await loadApi();
    sessionStorage.setItem("ajax.pwa.session-expiry-recovered", "1");
    mockFetch(() => Promise.resolve(new Response(null, { status: 500 })));
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "http", status: 500 });
    expect(sessionStorage.getItem("ajax.pwa.session-expiry-recovered")).toBe("1");
  });

  it("renews and retries a version 401 during restart polling", async () => {
    await loadApi();
    await withFakeTimers(async () => {
      let versionCalls = 0;
      mockFetch((path) => {
        if (path === "/api/health") return Promise.resolve(json({ ok: true }));
        if (path === "/api/session") return Promise.resolve(json({ ok: true }));
        if (path === "/api/version") {
          versionCalls += 1;
          return Promise.resolve(
            versionCalls === 1 ? new Response(null, { status: 401 }) : json({ version: "2.0.0" }),
          );
        }
        return Promise.reject(new Error(`unexpected fetch: ${path}`));
      });
      const promise = api.waitForServerRestart({
        timeoutMs: 5000,
        pollMs: 500,
        previousVersion: "1.0.0",
      });
      await vi.advanceTimersByTimeAsync(1500);
      await expect(promise).resolves.toBe(true);
      expect(versionCalls).toBe(2);
      expect(fetch).toHaveBeenCalledWith("/api/version", versionGetInit);
      expect(vi.mocked(fetch).mock.calls.filter(([path]) => String(path) === "/api/session")).toHaveLength(1);
      expect(navigate).not.toHaveBeenCalled();
    });
  });

  it("navigates once when version renewal fails during restart polling", async () => {
    await loadApi();
    await withFakeTimers(async () => {
      mockFetch((path) => {
        if (path === "/api/health") return Promise.resolve(json({ ok: true }));
        if (path === "/api/version") return Promise.resolve(new Response(null, { status: 401 }));
        if (path === "/api/session") return Promise.resolve(json({ ok: false }, 503));
        return Promise.reject(new Error(`unexpected fetch: ${path}`));
      });
      const promise = api.waitForServerRestart({
        timeoutMs: 1000,
        pollMs: 200,
        previousVersion: "1.0.0",
      });
      await vi.advanceTimersByTimeAsync(1500);
      await expect(promise).resolves.toBe(false);
      expect(navigate).toHaveBeenCalledTimes(1);
      expectCockpitReloadNavigation(String(navigate.mock.calls[0][0]));
    });
  });

  it("reloads a hash route and remembers the route", async () => {
    await loadApi();
    localStorage.clear();
    const hashUrl = `${cockpitUrl}#/session/web/x`;
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { href: hashUrl, hash: "#/session/web/x", replace: (url: string) => navigate(url) },
    });
    expiredFetch();
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(navigate).toHaveBeenCalledTimes(1);
    const navigatedUrl = String(navigate.mock.calls[0][0]);
    expect(navigatedUrl.split("#")[0]).not.toBe(hashUrl.split("#")[0]);
    expectCockpitReloadNavigation(navigatedUrl, hashUrl);
    const remembered = JSON.parse(localStorage.getItem("ajax.pwa.sign-in-return") ?? "null") as { hash?: unknown; at?: unknown };
    expect(remembered.hash).toBe("#/session/web/x");
    expect(typeof remembered.at).toBe("number");
  });

  it("rejects as auth-proxy and navigates once when renewal itself returns 401", async () => {
    await loadApi();
    mockFetch((path) =>
      path === "/api/session"
        ? Promise.resolve(new Response(null, { status: 401 }))
        : Promise.resolve(new Response(null, { status: 401 })),
    );
    await expect(api.fetchCockpit()).rejects.toMatchObject({ kind: "auth-proxy", status: 401 });
    expect(navigate).toHaveBeenCalledTimes(1);
    expectCockpitReloadNavigation(String(navigate.mock.calls[0][0]));
  });

  it("allows a later attempt when location.replace throws", async () => {
    await loadApi();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: {
        href: cockpitUrl,
        hash: "",
        replace: () => {
          throw new Error("navigation failed");
        },
      },
    });
    expect(api.attemptSessionExpiryNavigation()).toBe(false);
    sessionStorage.clear();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { href: cockpitUrl, hash: "", replace: (url: string) => navigate(url) },
    });
    expect(api.attemptSessionExpiryNavigation()).toBe(true);
    expect(navigate).toHaveBeenCalledTimes(1);
    expectCockpitReloadNavigation(String(navigate.mock.calls[0][0]));
  });

  it("sends the XMLHttpRequest marker on protected GET and POST requests", async () => {
    await loadApi();
    mockFetch((path) => {
      if (path === "/api/cockpit") return Promise.resolve(json(validCockpit));
      if (path === "/api/operations") return Promise.resolve(json({ ok: true, state_changed: false }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });
    await api.fetchCockpit();
    await api.postOperation({ task_handle: "web/x", action: "review", request_id: "r" });
    expect(vi.mocked(fetch).mock.calls[0][1]?.headers).toEqual(expect.objectContaining(ajaxHeaders));
    expect(vi.mocked(fetch).mock.calls[1][1]?.headers).toEqual(expect.objectContaining(ajaxHeaders));
  });
});