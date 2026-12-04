import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  connectTaskBrowser,
  GLOBAL_BROWSER_HANDLE,
  normalizeNavigateUrl,
  type BrowserConnection,
} from "./browserConnection";

const renewBrowserSession = vi.fn<() => Promise<void>>();
vi.mock("@/shared/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/shared/lib/api")>();
  return { ...actual, renewBrowserSession: () => renewBrowserSession() };
});

type SocketHandler = (event?: Event | MessageEvent) => void;

class MockWebSocket {
  static OPEN = 1;
  static instances: MockWebSocket[] = [];
  readyState = 0;
  url: string;
  binaryType = "blob";
  sent: string[] = [];
  private handlers = new Map<string, SocketHandler[]>();

  constructor(url: string) {
    this.url = url;
    MockWebSocket.instances.push(this);
  }

  addEventListener(type: string, handler: SocketHandler) {
    const list = this.handlers.get(type) ?? [];
    list.push(handler);
    this.handlers.set(type, list);
  }

  removeEventListener(type: string, handler: SocketHandler) {
    const list = this.handlers.get(type);
    if (!list) return;
    const index = list.indexOf(handler);
    if (index >= 0) list.splice(index, 1);
  }

  close() {
    this.readyState = 3;
    this.fire("close");
  }

  send(data: string) {
    this.sent.push(data);
  }

  fire(type: string, event?: Event | MessageEvent) {
    for (const handler of this.handlers.get(type) ?? []) {
      handler(event);
    }
  }
}

describe("connectTaskBrowser", () => {
  let connection: BrowserConnection;
  let frames: ArrayBuffer[] = [];
  let tabPayloads: unknown[] = [];
  let viewportPayloads: unknown[] = [];
  let actionPayloads: unknown[] = [];
  let statuses: string[] = [];
  let lockPayloads: unknown[] = [];
  let modePayloads: unknown[] = [];
  let allTabsPayloads: unknown[] = [];
  let fieldPayloads: unknown[] = [];

  beforeEach(() => {
    vi.useFakeTimers();
    MockWebSocket.instances = [];
    frames = [];
    tabPayloads = [];
    viewportPayloads = [];
    actionPayloads = [];
    statuses = [];
    lockPayloads = [];
    modePayloads = [];
    allTabsPayloads = [];
    fieldPayloads = [];
    renewBrowserSession.mockReset();
    renewBrowserSession.mockResolvedValue(undefined);
    vi.stubGlobal("WebSocket", MockWebSocket);
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    Object.defineProperty(window, "location", {
      value: { protocol: "https:", host: "ajax.local" },
      configurable: true,
    });
  });

  afterEach(() => {
    connection?.dispose();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  function latestSocket(): MockWebSocket {
    const socket = MockWebSocket.instances.at(-1);
    if (!socket) throw new Error("expected a websocket dial");
    return socket;
  }

  function createConnection() {
    connection = connectTaskBrowser("test-handle", {
      onFrame: (buf) => frames.push(buf),
      onTabs: (tabs) => tabPayloads.push(tabs),
      onViewport: (w, h) => viewportPayloads.push({ w, h }),
      onAction: (kind, rect) => actionPayloads.push({ kind, rect }),
      onStatus: (status) => statuses.push(status),
      onOpen: () => {},
      onLock: (holder) => lockPayloads.push(holder),
      onMode: (mode, viewport) => modePayloads.push({ mode, viewport }),
      onAllTabs: (tabs) => allTabsPayloads.push(tabs),
      onFields: (rects) => fieldPayloads.push(rects),
    });
    return connection;
  }

  it("dials the global browser socket for the global handle", () => {
    connection = connectTaskBrowser(GLOBAL_BROWSER_HANDLE, {
      onFrame: () => {},
      onTabs: () => {},
      onViewport: () => {},
      onAction: () => {},
      onStatus: () => {},
      onOpen: () => {},
      onLock: () => {},
    });
    expect(latestSocket().url).toBe("wss://ajax.local/api/browser");
  });

  it("sends hello on open with the given resize dimensions", () => {
    createConnection();
    connection.resize(400, 300, 2);
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "hello", width: 400, height: 300, dpr: 2 }),
    );
  });

  it("sends ack and resize hello payloads", () => {
    createConnection();
    connection.resize(320, 240, 1);
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    connection.ack();
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "ack" }));
    connection.resize(640, 480, 3);
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "hello", width: 640, height: 480, dpr: 3 }),
    );
  });

  it("dispatches tabs, viewport, and action JSON", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", {
      data: JSON.stringify({
        type: "tabs",
        tabs: [{ id: "1", url: "https://example.com", title: "Ex", active: true }],
      }),
    } as MessageEvent);
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "viewport", width: 390, height: 844 }),
    } as MessageEvent);
    latestSocket().fire("message", {
      data: JSON.stringify({
        type: "action",
        kind: "click",
        rect: { x: 1, y: 2, width: 3, height: 4 },
      }),
    } as MessageEvent);
    expect(tabPayloads).toHaveLength(1);
    expect(viewportPayloads).toEqual([{ w: 390, h: 844 }]);
    expect(actionPayloads).toEqual([
      { kind: "click", rect: { x: 1, y: 2, width: 3, height: 4 } },
    ]);
  });

  it("dispatches fields rects and drops malformed entries", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", {
      data: JSON.stringify({
        type: "fields",
        rects: [
          { x: 1, y: 2, width: 30, height: 40 },
          { x: "bad", y: 2, width: 30, height: 40 },
          { x: NaN, y: 2 },
        ],
      }),
    } as MessageEvent);
    expect(fieldPayloads).toEqual([[{ x: 1, y: 2, width: 30, height: 40 }]]);
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "fields", rects: "nope" }),
    } as MessageEvent);
    expect(fieldPayloads).toHaveLength(1);
  });

  it("sends history back, forward, and reload payloads", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    connection.history("back");
    connection.history("forward");
    connection.history("reload");
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "history", action: "back" }));
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "history", action: "forward" }));
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "history", action: "reload" }));
  });

  it("parses agent and user lock messages", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "lock", holder: "agent" }),
    } as MessageEvent);
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "lock", holder: "user", handle: "web/fix" }),
    } as MessageEvent);
    expect(lockPayloads).toEqual([{ kind: "agent" }, { kind: "user", handle: "web/fix" }]);
  });

  it("ignores malformed lock messages", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "lock", holder: "user" }),
    } as MessageEvent);
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "lock", holder: "nope" }),
    } as MessageEvent);
    expect(lockPayloads).toHaveLength(0);
  });

  it("sends take, release, tap, scroll, text, key, and tab when open", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    connection.take();
    connection.release();
    connection.tap(10, 20);
    connection.scroll(1, 2, 0, 3);
    connection.text("hello");
    connection.key("Enter");
    connection.switchTab("tab-1");
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "take" }));
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "release" }));
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "tap", x: 10, y: 20 }));
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "scroll", x: 1, y: 2, dx: 0, dy: 3 }),
    );
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "text", text: "hello" }));
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "key", key: "Enter" }));
    expect(latestSocket().sent).toContainEqual(JSON.stringify({ type: "tab", id: "tab-1" }));
  });

  it("sends touch payloads for each phase when open", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    connection.touch("start", 5, 6);
    connection.touch("move", 7, 8);
    connection.touch("end", 9, 10);
    connection.touch("cancel", 11, 12);
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "touch", phase: "start", x: 5, y: 6 }),
    );
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "touch", phase: "move", x: 7, y: 8 }),
    );
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "touch", phase: "end", x: 9, y: 10 }),
    );
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "touch", phase: "cancel", x: 11, y: 12 }),
    );
  });

  it("drops touch payloads when socket is not open", () => {
    createConnection();
    connection.touch("start", 1, 2);
    expect(latestSocket().sent).toHaveLength(0);
  });

  it("drops outgoing messages when socket is not open", () => {
    createConnection();
    connection.take();
    connection.tap(1, 2);
    expect(latestSocket().sent).toHaveLength(0);
  });

  it("routes binary frames to onFrame", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    const buf = new Uint8Array([0xff, 0xd8, 0xff]).buffer;
    latestSocket().fire("message", { data: buf } as MessageEvent);
    expect(frames).toHaveLength(1);
    expect(frames[0]).toBe(buf);
  });

  it("parses mode and all_tabs messages", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "mode", mode: "headless", viewport: "mobile" }),
    } as MessageEvent);
    latestSocket().fire("message", {
      data: JSON.stringify({
        type: "all_tabs",
        tabs: [
          {
            id: "1",
            url: "https://example.com",
            title: "Ex",
            active: true,
            owner: GLOBAL_BROWSER_HANDLE,
          },
        ],
      }),
    } as MessageEvent);
    expect(modePayloads).toEqual([{ mode: "headless", viewport: "mobile" }]);
    expect(allTabsPayloads).toHaveLength(1);
    expect(allTabsPayloads[0]).toEqual([
      {
        id: "1",
        url: "https://example.com",
        title: "Ex",
        active: true,
        owner: GLOBAL_BROWSER_HANDLE,
      },
    ]);
  });

  it("sends navigate when requested", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    connection.navigate("https://example.com");
    expect(latestSocket().sent).toContainEqual(
      JSON.stringify({ type: "navigate", url: "https://example.com" }),
    );
  });

  it("dispatches onError for error messages", () => {
    const errors: string[] = [];
    connection = connectTaskBrowser("test-handle", {
      onFrame: () => {},
      onTabs: () => {},
      onViewport: () => {},
      onAction: () => {},
      onStatus: () => {},
      onOpen: () => {},
      onLock: () => {},
      onError: (message) => errors.push(message),
    });
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", {
      data: JSON.stringify({ type: "error", message: "tab switch failed" }),
    } as MessageEvent);
    expect(errors).toEqual(["tab switch failed"]);
  });

  it("ignores unknown JSON messages", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", { data: JSON.stringify({ type: "nope" }) } as MessageEvent);
    expect(tabPayloads).toHaveLength(0);
    expect(viewportPayloads).toHaveLength(0);
    expect(actionPayloads).toHaveLength(0);
    expect(lockPayloads).toHaveLength(0);
  });

  it("reconnects with backoff after close", async () => {
    createConnection();
    connection.resize(100, 100, 1);
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("close");
    expect(statuses).toContain("reconnecting");
    await vi.advanceTimersByTimeAsync(1000);
    expect(MockWebSocket.instances).toHaveLength(2);
  });

  it("renewBrowserSession once if first dial fails", async () => {
    createConnection();
    latestSocket().fire("close");
    await vi.advanceTimersByTimeAsync(0);
    expect(renewBrowserSession).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(0);
    expect(MockWebSocket.instances.length).toBeGreaterThanOrEqual(2);
  });
});

describe("normalizeNavigateUrl", () => {
  it("keeps explicit schemes", () => {
    expect(normalizeNavigateUrl("ftp://files.test")).toBe("ftp://files.test");
    expect(normalizeNavigateUrl("https://example.com")).toBe("https://example.com");
  });

  it("uses http for local and dev hosts", () => {
    expect(normalizeNavigateUrl("localhost:3000/login")).toBe("http://localhost:3000/login");
    expect(normalizeNavigateUrl("127.0.0.1")).toBe("http://127.0.0.1");
    expect(normalizeNavigateUrl("[::1]/path")).toBe("http://[::1]/path");
    expect(normalizeNavigateUrl("dev.local")).toBe("http://dev.local");
    expect(normalizeNavigateUrl("app.test/page")).toBe("http://app.test/page");
    expect(normalizeNavigateUrl("svc.internal")).toBe("http://svc.internal");
  });

  it("uses https for public hosts", () => {
    expect(normalizeNavigateUrl("example.com")).toBe("https://example.com");
    expect(normalizeNavigateUrl("news.ycombinator.com")).toBe("https://news.ycombinator.com");
  });
});