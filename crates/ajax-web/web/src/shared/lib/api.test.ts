import { describe, it, expect, vi, afterEach } from "vitest";
import {
  checkHealth,
  postOperation,
  restartServer,
  startDevDeploy,
  startUpdate,
  startTask,
  fetchCockpit,
  fetchDetail,
  fetchVersion,
  openTaskTerminalSocket,
  taskTerminalWebSocketUrl,
  createTerminalClientId,
  waitForServerRestart,
  fetchTaskSandbox,
  setTaskSandbox,
} from "./api";

type FetchMock = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response> | Response;

function mockFetch(impl: FetchMock) {
  vi.stubGlobal("fetch", vi.fn(impl));
}

afterEach(() => {
  vi.unstubAllGlobals();
});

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

const validDetail = {
  qualified_handle: "web/x",
  repo: "web",
  title: "Fix x",
  branch: "ajax/x",
  base_branch: "main",
  worktree_path: "/repo/web__worktrees/ajax-x",
  tmux_session: "ajax-web-x",
  lifecycle: "Active",
  agent: "Codex",
  agent_status: "Waiting",
  status: "waiting",
  actions: [],
  annotations: [],
  created_unix_secs: 1700000000,
  last_activity_unix_secs: 1700000100,
  agent_attempts: [],
};

const operationRequest = {
  task_handle: "web/x",
  action: "review",
  request_id: "operate-request",
};

const ajaxHeaders = { "X-Requested-With": "XMLHttpRequest" };

const getInit = {
  cache: "no-store",
  credentials: "same-origin",
  headers: ajaxHeaders,
  signal: expect.any(AbortSignal),
};

const cockpitGetInit = {
  ...getInit,
  redirect: "manual",
  headers: { ...ajaxHeaders, "X-Ajax-Foreground": "1" },
};

const sessionPostInit = {
  method: "POST",
  cache: "no-store",
  credentials: "same-origin",
  redirect: "manual",
  headers: ajaxHeaders,
  signal: expect.any(AbortSignal),
};

const postJsonInit = {
  method: "POST",
  headers: { ...ajaxHeaders, "content-type": "application/json" },
  cache: "no-store",
  credentials: "same-origin",
  redirect: "manual",
};

async function withFakeTimers(run: () => Promise<void>) {
  vi.useFakeTimers();
  try {
    await run();
  } finally {
    vi.useRealTimers();
  }
}

describe("fetchCockpit", () => {
  it("returns a validated cockpit on success", async () => {
    mockFetch(() => json(validCockpit));
    const cockpit = await fetchCockpit();
    expect(cockpit.cards).toEqual([]);
  });

  it.each([
    ["malformed shape", () => json({ nope: true }), "incompatible"],
    ["fetch rejects", () => Promise.reject(new Error("offline")), "network"],
  ] as const)("%s", async (_label, response, kind) => {
    mockFetch(() => response());
    await expect(fetchCockpit()).rejects.toMatchObject({ kind });
  });
});

describe("fetchDetail #1627", () => {
  it.each([
    [
      "server error message",
      () => json({ ok: false, error: "task not found: web/fix-login" }, 404),
      { message: "task not found: web/fix-login", status: 404 },
    ],
    [
      "empty error body",
      () => new Response("", { status: 500 }),
      { message: "HTTP 500", status: 500 },
    ],
  ] as const)("%s", async (_label, response, expected) => {
    mockFetch(() => response());
    const handle = expected.status === 500 ? "web/x" : "web/fix-login";
    await expect(fetchDetail(handle)).rejects.toMatchObject(expected);
  });
});

describe("GET transport options", () => {
  it("sends same-origin credentials for protected Access routes", async () => {
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/cockpit") return Promise.resolve(json(validCockpit));
      if (path === "/api/version") return Promise.resolve(json({ version: "test" }));
      if (path === "/api/health") return Promise.resolve(json({ ok: true }));
      if (path === "/api/tasks/web%2Fx") return Promise.resolve(json(validDetail));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    await fetchCockpit();
    await fetchVersion();
    await checkHealth();
    await fetchDetail("web/x");

    expect(fetch).toHaveBeenCalledWith("/api/cockpit", cockpitGetInit);
    expect(fetch).toHaveBeenCalledWith("/api/version", { ...getInit, redirect: "manual" });
    expect(fetch).toHaveBeenCalledWith("/api/health", getInit);
    expect(fetch).toHaveBeenCalledWith("/api/tasks/web%2Fx", { ...getInit, redirect: "manual" });
  });
});

describe("GET request timeouts", () => {
  it("GET requests carry a per-call abort timeout signal", async () => {
    mockFetch(() => json(validCockpit));
    await fetchCockpit();
    const [, init] = vi.mocked(fetch).mock.calls[0];
    expect(init?.signal).toBeInstanceOf(AbortSignal);
    expect((init?.signal as AbortSignal).aborted).toBe(false);
  });

  it("session renewal POST carries an abort timeout signal", async () => {
    let cockpitCalls = 0;
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        return Promise.resolve(
          cockpitCalls === 1
            ? json({ ok: false, error: "browser session required" }, 401)
            : json(validCockpit),
        );
      }
      if (path === "/api/session") return Promise.resolve(json({ ok: true }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    await fetchCockpit();

    const sessionCall = vi
      .mocked(fetch)
      .mock.calls.find(([path]) => String(path) === "/api/session");
    expect(sessionCall?.[1]?.signal).toBeInstanceOf(AbortSignal);
  });

  it("mutation POSTs stay unbounded", async () => {
    mockFetch(() => json({ ok: true, state_changed: false }));
    await postOperation({ task_handle: "web/x", action: "review", request_id: "r" });
    const [, init] = vi.mocked(fetch).mock.calls[0];
    expect(init?.signal).toBeUndefined();
  });

  it("each call gets a fresh, unaborted signal", async () => {
    mockFetch(() => json(validCockpit));
    await fetchCockpit();
    await fetchCockpit();
    const signalA = vi.mocked(fetch).mock.calls[0][1]?.signal as AbortSignal;
    const signalB = vi.mocked(fetch).mock.calls[1][1]?.signal as AbortSignal;
    expect(signalA).toBeInstanceOf(AbortSignal);
    expect(signalB).toBeInstanceOf(AbortSignal);
    expect(signalA).not.toBe(signalB);
    expect(signalA.aborted).toBe(false);
    expect(signalB.aborted).toBe(false);
  });
});

describe("browser session renewal", () => {
  it("renews the browser session once after a cockpit 401 and retries the GET", async () => {
    let cockpitCalls = 0;
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        return Promise.resolve(
          cockpitCalls === 1
            ? json({ ok: false, error: "browser session required" }, 401)
            : json(validCockpit),
        );
      }
      if (path === "/api/session") return Promise.resolve(json({ ok: true }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    const cockpit = await fetchCockpit();

    expect(cockpit.cards).toEqual([]);
    expect(fetch).toHaveBeenNthCalledWith(1, "/api/cockpit", cockpitGetInit);
    expect(fetch).toHaveBeenNthCalledWith(2, "/api/session", sessionPostInit);
    expect(fetch).toHaveBeenNthCalledWith(3, "/api/cockpit", cockpitGetInit);
  });

  it("omits the foreground header when the document is hidden", async () => {
    const descriptor = Object.getOwnPropertyDescriptor(Document.prototype, "visibilityState");
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "hidden",
    });
    try {
      mockFetch(() => json(validCockpit));
      await fetchCockpit();
      expect(fetch).toHaveBeenCalledWith("/api/cockpit", {
        ...getInit,
        redirect: "manual",
      });
    } finally {
      if (descriptor) {
        Object.defineProperty(Document.prototype, "visibilityState", descriptor);
      }
      delete (document as { visibilityState?: string }).visibilityState;
    }
  });

  it("renews the browser session once after a mutation 401 and retries the same POST", async () => {
    let operationCalls = 0;
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/operations") {
        operationCalls += 1;
        return Promise.resolve(
          operationCalls === 1
            ? json({ ok: false, state_changed: false, error: "browser session required" }, 401)
            : json({ ok: true, state_changed: true, cockpit: validCockpit, output: "done" }),
        );
      }
      if (path === "/api/session") return Promise.resolve(json({ ok: true }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    const result = await postOperation(operationRequest);

    expect(result.ok).toBe(true);
    const operationInit = { ...postJsonInit, body: JSON.stringify(operationRequest) };
    expect(fetch).toHaveBeenNthCalledWith(1, "/api/operations", operationInit);
    expect(fetch).toHaveBeenNthCalledWith(2, "/api/session", sessionPostInit);
    expect(fetch).toHaveBeenNthCalledWith(3, "/api/operations", operationInit);
  });

  it("surfaces stale-session when a retried mutation still returns 401", async () => {
    let operationCalls = 0;
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/operations") {
        operationCalls += 1;
        return Promise.resolve(json({ ok: false, error: "browser session required" }, 401));
      }
      if (path === "/api/session") return Promise.resolve(json({ ok: true }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    await expect(postOperation(operationRequest)).rejects.toMatchObject({
      kind: "stale-session",
    });
    expect(operationCalls).toBe(2);
  });

  it("surfaces stale-session when renewal fails", async () => {
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        return Promise.resolve(json({ ok: false, error: "browser session required" }, 401));
      }
      if (path === "/api/session") {
        return Promise.resolve(json({ ok: false, error: "renew failed" }, 503));
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    await expect(fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
  });

  it("surfaces stale-session when renewal returns an unsuccessful JSON body", async () => {
    let cockpitCalls = 0;
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        return Promise.resolve(json({ ok: false, error: "browser session required" }, 401));
      }
      if (path === "/api/session") {
        return Promise.resolve(json({ ok: false, error: "renew failed" }));
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    await expect(fetchCockpit()).rejects.toMatchObject({ kind: "stale-session" });
    expect(cockpitCalls).toBe(1);
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("shares one session renewal across concurrent protected 401s", async () => {
    let cockpitCalls = 0;
    let detailCalls = 0;
    let releaseSession!: () => void;
    const sessionStarted = new Promise<void>((resolve) => {
      releaseSession = resolve;
    });
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/cockpit") {
        cockpitCalls += 1;
        return Promise.resolve(cockpitCalls === 1 ? json({ ok: false }, 401) : json(validCockpit));
      }
      if (path === "/api/tasks/web%2Fx") {
        detailCalls += 1;
        return Promise.resolve(detailCalls === 1 ? json({ ok: false }, 401) : json(validDetail));
      }
      if (path === "/api/session") {
        return sessionStarted.then(() => json({ ok: true }));
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    const cockpitPromise = fetchCockpit();
    const detailPromise = fetchDetail("web/x");
    await Promise.resolve();
    releaseSession();

    await expect(cockpitPromise).resolves.toMatchObject({ cards: [] });
    await expect(detailPromise).resolves.toMatchObject({ qualified_handle: "web/x" });
    const sessionCalls = vi
      .mocked(fetch)
      .mock.calls.filter(([path]) => String(path) === "/api/session");
    expect(sessionCalls).toHaveLength(1);
  });

  it("does not renew the browser session for health checks", async () => {
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/health") return Promise.resolve(json({ ok: false }, 401));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    await expect(checkHealth()).resolves.toBe(false);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledWith("/api/health", getInit);
  });
});

describe("postOperation", () => {
  it("returns the refreshed cockpit projection on success", async () => {
    mockFetch(() =>
      json({ ok: true, state_changed: true, cockpit: validCockpit, output: "done" }),
    );
    const result = await postOperation({
      task_handle: "web/x",
      action: "review",
      request_id: "r",
    });
    expect(result.ok).toBe(true);
    expect(result.response.cockpit?.cards).toEqual([]);
  });

  it.each([
    [
      "non-JSON response",
      () => new Response("boom", { status: 500, headers: { "content-type": "text/plain" } }),
    ],
    [
      "malformed envelope",
      () => json({ ok: true, cockpit: { cards: "not-an-array" } }),
    ],
  ] as const)("rejects %s as incompatible", async (_label, response) => {
    mockFetch(response);
    await expect(
      postOperation({ task_handle: "web/x", action: "review", request_id: "r" }),
    ).rejects.toMatchObject({ kind: "incompatible" });
  });

  it("preserves server request_id and error detail on non-2xx responses", async () => {
    mockFetch(() =>
      json(
        {
          ok: false,
          request_id: "operate-request-409",
          error: "operation already in progress",
          state_changed: false,
        },
        409,
      ),
    );
    const result = await postOperation({
      task_handle: "web/x",
      action: "review",
      request_id: "operate-request-409",
    });
    expect(result.ok).toBe(false);
    expect(result.response.request_id).toBe("operate-request-409");
    expect(result.response.error).toBe("operation already in progress");
    expect(result.error?.message).toBe("operation already in progress");
    expect(result.error?.body?.request_id).toBe("operate-request-409");
    expect(result.error?.kind).toBe("conflict");
  });

  it("populates ApiError.code from a 409 response code field", async () => {
    mockFetch(() =>
      json(
        {
          ok: false,
          request_id: "operate-request-409",
          error: "operation already in progress",
          code: "conflict",
          state_changed: false,
        },
        409,
      ),
    );
    const result = await postOperation({
      task_handle: "web/x",
      action: "review",
      request_id: "operate-request-409",
    });
    expect(result.ok).toBe(false);
    expect(result.error?.code).toBe("conflict");
    expect(result.response.code).toBe("conflict");
  });

  it("preserves server request_id and error detail when start-task conflicts", async () => {
    mockFetch(() =>
      json(
        {
          ok: false,
          request_id: "start-request-409",
          error: "task start already in progress",
        },
        409,
      ),
    );
    const result = await startTask({
      repo: "web",
      title: "Fix x",
      agent: "codex",
      request_id: "start-request-409",
    });
    expect(result.ok).toBe(false);
    expect(result.response.request_id).toBe("start-request-409");
    expect(result.response.error).toBe("task start already in progress");
    expect(result.error?.body?.request_id).toBe("start-request-409");
    expect(result.error?.message).toBe("task start already in progress");
  });
});

describe("POST transport options", () => {
  it("sends same-origin credentials for protected Access mutations", async () => {
    const startRequest = {
      repo: "web",
      title: "Fix x",
      agent: "codex",
      request_id: "start-request",
    };
    mockFetch((input) => {
      const path = String(input);
      if (path === "/api/operations") {
        return Promise.resolve(json({ ok: true, state_changed: false }));
      }
      if (path === "/api/tasks") {
        return Promise.resolve(json({ ok: true, state_changed: true, cockpit: validCockpit }));
      }
      if (path === "/api/server/restart") {
        return Promise.resolve(json({ ok: true, restarting: true }));
      }
      if (path === "/api/update") {
        return Promise.resolve(json({ ok: true }));
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });

    await postOperation(operationRequest);
    await startTask(startRequest);
    await restartServer();
    await startUpdate("dev");

    expect(fetch).toHaveBeenCalledWith("/api/operations", {
      ...postJsonInit,
      body: JSON.stringify(operationRequest),
    });
    expect(fetch).toHaveBeenCalledWith("/api/tasks", {
      ...postJsonInit,
      body: JSON.stringify(startRequest),
    });
    expect(fetch).toHaveBeenCalledWith("/api/server/restart", {
      ...postJsonInit,
      body: JSON.stringify({}),
    });
    expect(fetch).toHaveBeenCalledWith("/api/update", {
      ...postJsonInit,
      body: JSON.stringify({ channel: "dev" }),
    });
  });
});

describe("startDevDeploy", () => {
  it("issue #1035 accepts HTTP 202 and posts the task handle", async () => {
    mockFetch((input, init) => {
      const path = String(input);
      if (path !== "/api/dev-deploy") {
        return Promise.reject(new Error(`unexpected fetch: ${path}`));
      }
      expect(init?.method).toBe("POST");
      expect(JSON.parse(String(init?.body))).toEqual({ task_handle: "ajax-cli/demo" });
      return Promise.resolve(
        json(
          {
            ok: true,
            deploy: {
              phase: "building",
              phase_label: "Building",
              shared_slot: true,
              active: true,
              error: null,
              occupant: null,
            },
            message: "Test in Dev started for the shared Ajax Dev slot",
          },
          202,
        ),
      );
    });

    const response = await startDevDeploy("ajax-cli/demo");

    expect(response.ok).toBe(true);
    expect(response.deploy.phase).toBe("building");
    expect(response.deploy.active).toBe(true);
  });
});

describe("startUpdate", () => {
  it("surfaces the server refusal message", async () => {
    mockFetch(() =>
      Promise.resolve(json({ ok: false, error: "an update is already in progress" }, 409)),
    );

    await expect(startUpdate("release")).rejects.toThrow("an update is already in progress");
  });
});

describe("waitForServerRestart #850", () => {
  it.each([
    [
      "single immediate health 200",
      { timeoutMs: 1500, pollMs: 500, advance: 2000 },
      false,
      () => {
        mockFetch((input) => {
          const path = String(input);
          if (path === "/api/health") return Promise.resolve(json({ ok: true }));
          if (path === "/api/version") return Promise.resolve(json({ version: "1.0.0" }));
          return Promise.reject(new Error(`unexpected fetch: ${path}`));
        });
      },
    ],
    [
      "health fails then succeeds twice",
      { timeoutMs: 5000, pollMs: 500, advance: 2500 },
      true,
      () => {
        const healthSequence = [true, false, true, true];
        mockFetch((input) => {
          const path = String(input);
          if (path === "/api/health") {
            const healthy = healthSequence.shift() ?? true;
            return Promise.resolve(json({ ok: healthy }, healthy ? 200 : 503));
          }
          if (path === "/api/version") return Promise.resolve(json({ version: "1.0.0" }));
          return Promise.reject(new Error(`unexpected fetch: ${path}`));
        });
      },
    ],
    [
      "version changes when down edge missed",
      { timeoutMs: 5000, pollMs: 500, advance: 2500 },
      true,
      () => {
        let versionCalls = 0;
        mockFetch((input) => {
          const path = String(input);
          if (path === "/api/health") return Promise.resolve(json({ ok: true }));
          if (path === "/api/version") {
            versionCalls += 1;
            return Promise.resolve(json({ version: versionCalls < 2 ? "1.0.0" : "2.0.0" }));
          }
          return Promise.reject(new Error(`unexpected fetch: ${path}`));
        });
      },
    ],
    [
      "health never drops and version never changes",
      { timeoutMs: 1000, pollMs: 200, advance: 1500 },
      false,
      () => {
        mockFetch((input) => {
          const path = String(input);
          if (path === "/api/health") return Promise.resolve(json({ ok: true }));
          if (path === "/api/version") return Promise.resolve(json({ version: "1.0.0" }));
          return Promise.reject(new Error(`unexpected fetch: ${path}`));
        });
      },
    ],
  ] as const)("%s", async (_label, opts, expected, setup) => {
    await withFakeTimers(async () => {
      setup();
      const promise = waitForServerRestart({
        timeoutMs: opts.timeoutMs,
        pollMs: opts.pollMs,
        previousVersion: "1.0.0",
      });
      await vi.advanceTimersByTimeAsync(opts.advance);
      await expect(promise).resolves.toBe(expected);
    });
  });
});

describe("createTerminalClientId", () => {
  it("generates allowlisted fresh ids per call", () => {
    const first = createTerminalClientId();
    const second = createTerminalClientId();
    expect(first).toMatch(/^[A-Za-z0-9_-]{8,64}$/);
    expect(first).not.toBe(second);
  });
});

describe("task terminal socket helpers", () => {
  function stubLocation(protocol: string, host: string) {
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { protocol, host },
    });
  }

  it.each([
    ["https:", "ajax.local:8787", "wss://ajax.local:8787/api/tasks/web%2Ffix-login/terminal"],
    ["http:", "localhost:8788", "ws://localhost:8788/api/tasks/web%2Ffix-login/terminal"],
  ] as const)("builds terminal websocket URL for %s", (protocol, host, expected) => {
    stubLocation(protocol, host);
    expect(taskTerminalWebSocketUrl("web/fix-login")).toBe(expected);
  });

  it("opens a websocket at the task terminal URL", () => {
    stubLocation("https:", "ajax.local:8787");
    const socket = openTaskTerminalSocket("web/fix-login");
    expect(socket.url).toBe("wss://ajax.local:8787/api/tasks/web%2Ffix-login/terminal");
    socket.close();
  });

  it("includes client id and seed=0 when both are requested", () => {
    stubLocation("https:", "ajax.local:8787");
    const url = taskTerminalWebSocketUrl("web/fix-login", false, "tab-client-1");
    const parsed = new URL(url.replace(/^wss:/, "https:"));
    expect(parsed.searchParams.get("client")).toBe("tab-client-1");
    expect(parsed.searchParams.get("seed")).toBe("0");
  });

  it("omits client param when not provided", () => {
    stubLocation("https:", "ajax.local:8787");
    expect(taskTerminalWebSocketUrl("web/fix-login")).not.toContain("client=");
  });
});

describe("task sandbox", () => {
  it("fetches the per-task sandbox state from the encoded handle path", async () => {
    mockFetch(() => json({ ok: true, enabled: true, lockedByEnv: false }));
    await expect(fetchTaskSandbox("web/x")).resolves.toEqual({
      enabled: true,
      lockedByEnv: false,
    });
    const [url, init] = vi.mocked(fetch).mock.calls[0];
    expect(url).toBe("/api/tasks/web%2Fx/sandbox");
    expect(init?.method).toBeUndefined();
  });

  it("surfaces the server error string when the sandbox GET fails", async () => {
    mockFetch(() => json({ ok: false, error: "task not found" }, 404));
    await expect(fetchTaskSandbox("web/x")).rejects.toMatchObject({
      message: "task not found",
      status: 404,
    });
  });

  it("posts the enabled flag to the encoded handle path and returns the new state", async () => {
    mockFetch(() => json({ ok: true, enabled: false, lockedByEnv: false }));
    await expect(setTaskSandbox("web/x", false)).resolves.toEqual({
      enabled: false,
      lockedByEnv: false,
    });
    const [url, init] = vi.mocked(fetch).mock.calls[0];
    expect(url).toBe("/api/tasks/web%2Fx/sandbox");
    expect(init?.method).toBe("POST");
    expect(JSON.parse(String(init?.body))).toEqual({ enabled: false });
  });

  it("surfaces the server error string when the env locks the sandbox (409)", async () => {
    mockFetch(() =>
      json({ ok: false, error: "AJAX_SANDBOX=off locks the sandbox for every task" }, 409),
    );
    await expect(setTaskSandbox("web/x", true)).rejects.toMatchObject({
      kind: "conflict",
      message: "AJAX_SANDBOX=off locks the sandbox for every task",
      status: 409,
    });
  });
});