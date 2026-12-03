import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { connectTaskBrowser, type BrowserConnection } from "./browserConnection";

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

  beforeEach(() => {
    vi.useFakeTimers();
    MockWebSocket.instances = [];
    frames = [];
    tabPayloads = [];
    viewportPayloads = [];
    actionPayloads = [];
    statuses = [];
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
    });
    return connection;
  }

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

  it("routes binary frames to onFrame", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    const buf = new Uint8Array([0xff, 0xd8, 0xff]).buffer;
    latestSocket().fire("message", { data: buf } as MessageEvent);
    expect(frames).toHaveLength(1);
    expect(frames[0]).toBe(buf);
  });

  it("ignores unknown JSON messages", () => {
    createConnection();
    latestSocket().readyState = MockWebSocket.OPEN;
    latestSocket().fire("open");
    latestSocket().fire("message", { data: JSON.stringify({ type: "nope" }) } as MessageEvent);
    expect(tabPayloads).toHaveLength(0);
    expect(viewportPayloads).toHaveLength(0);
    expect(actionPayloads).toHaveLength(0);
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