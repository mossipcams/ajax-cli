import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  connectTaskTerminal,
  type TerminalConnection,
  type TerminalConnectionStatus,
} from "./terminalConnection";

const renewBrowserSession = vi.fn<() => Promise<void>>();
vi.mock("./api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./api")>();
  return { ...actual, renewBrowserSession: () => renewBrowserSession() };
});

type SocketHandler = (event?: Event | MessageEvent) => void;

class MockWebSocket {
  static OPEN = 1;
  static instances: MockWebSocket[] = [];
  readyState = 0;
  url: string;
  binaryType = "blob";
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
  close() {
    this.readyState = 3;
    this.fire("close");
  }
  send() {}
  fire(type: string, event?: Event | MessageEvent) {
    for (const handler of this.handlers.get(type) ?? []) handler(event);
  }
}

describe("connectTaskTerminal", () => {
  let connection: TerminalConnection;
  let statuses: TerminalConnectionStatus[] = [];
  let serverErrors: string[] = [];
  const FAIL_LIMIT = 5;

  beforeEach(() => {
    vi.useFakeTimers();
    MockWebSocket.instances = [];
    statuses = [];
    serverErrors = [];
    renewBrowserSession.mockReset();
    renewBrowserSession.mockResolvedValue(undefined);
    vi.stubGlobal("WebSocket", MockWebSocket);
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
  });

  afterEach(() => {
    connection?.dispose();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const sock = () => MockWebSocket.instances.at(-1)!;
  const clientId = (url: string) => new URL(url.replace(/^ws/, "http")).searchParams.get("client");
  const openSock = (s = sock()) => {
    s.readyState = MockWebSocket.OPEN;
    s.fire("open");
    return s;
  };

  function connect(opts: Partial<{
    onOutput: (t: string) => void;
    onOpen: (r: boolean, s: boolean) => void;
  }> = {}) {
    connection = connectTaskTerminal("test-handle", {
      onOutput: opts.onOutput ?? (() => {}),
      onServerError: (m) => serverErrors.push(m),
      onStatus: (s) => statuses.push(s),
      onOpen: opts.onOpen ?? (() => {}),
    });
    return connection;
  }

  async function closeNeverOpened() {
    sock().fire("close");
    await vi.advanceTimersByTimeAsync(0);
    vi.runOnlyPendingTimers();
  }

  async function latchUnavailable() {
    await closeNeverOpened();
    for (let i = 0; i < FAIL_LIMIT; i += 1) await closeNeverOpened();
    sock().fire("close");
    expect(statuses.at(-1)).toBe("unavailable");
  }

  function connectOpen(outputs: string[] = []) {
    connect({ onOutput: (t) => outputs.push(t) });
    return openSock();
  }

  function fireBin(s: MockWebSocket, bytes: Uint8Array) {
    s.fire("message", new MessageEvent("message", {
      data: bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
    }));
  }

  it("gives up after repeated immediate failures", async () => {
    connect();
    await latchUnavailable();
    const dials = MockWebSocket.instances.length;
    const n = statuses.length;
    vi.advanceTimersByTime(60_000);
    expect(MockWebSocket.instances.length).toBe(dials);
    expect(statuses.slice(n)).toEqual([]);
  });

  it("renews the browser session and at most once per disconnected episode", async () => {
    connect();
    sock().fire("close");
    await vi.advanceTimersByTimeAsync(0);
    expect(renewBrowserSession).toHaveBeenCalledTimes(1);
    expect(MockWebSocket.instances).toHaveLength(2);
    expect(MockWebSocket.instances[1].url).not.toContain("seed=0");
    expect(statuses.at(-1)).toBe("connecting");
    await closeNeverOpened();
    await closeNeverOpened();
    expect(renewBrowserSession).toHaveBeenCalledTimes(1);
  });

  it("falls back to backoff when session renewal fails", async () => {
    renewBrowserSession.mockRejectedValue(new Error("offline"));
    connect();
    sock().fire("close");
    await vi.advanceTimersByTimeAsync(0);
    expect(renewBrowserSession).toHaveBeenCalledTimes(1);
    expect(MockWebSocket.instances).toHaveLength(1);
    expect(statuses.at(-1)).toBe("reconnecting");
    vi.runOnlyPendingTimers();
    expect(MockWebSocket.instances).toHaveLength(2);
  });

  it("does not renew when an established socket drops", async () => {
    connect();
    openSock();
    sock().fire("close");
    await vi.advanceTimersByTimeAsync(0);
    expect(renewBrowserSession).not.toHaveBeenCalled();
  });

  it("re-arms the renewal after a successful open", async () => {
    connect();
    await closeNeverOpened();
    const r = sock();
    openSock(r);
    r.fire("close");
    await vi.advanceTimersByTimeAsync(0);
    vi.runOnlyPendingTimers();
    sock().fire("close");
    await vi.advanceTimersByTimeAsync(0);
    expect(renewBrowserSession).toHaveBeenCalledTimes(2);
  });

  it("backs off and gives up after repeated unstable opens", () => {
    connect();
    for (let i = 0; i < FAIL_LIMIT - 1; i += 1) {
      const s = openSock();
      const d = MockWebSocket.instances.length;
      s.fire("close");
      expect(statuses.at(-1)).toBe("reconnecting");
      vi.advanceTimersByTime(0);
      expect(MockWebSocket.instances).toHaveLength(d);
      vi.advanceTimersByTime(1000 * 2 ** i);
      expect(MockWebSocket.instances).toHaveLength(d + 1);
    }
    const s = openSock();
    const d = MockWebSocket.instances.length;
    s.fire("close");
    expect(statuses.at(-1)).toBe("unavailable");
    vi.advanceTimersByTime(60_000);
    expect(MockWebSocket.instances.length).toBe(d);
  });

  it("treats a server error frame as unavailable and blocks same-turn redial", () => {
    connect();
    openSock();
    sock().fire("message", new MessageEvent("message", {
      data: JSON.stringify({ type: "error", error: "tmux attach failed" }),
    }));
    sock().fire("close");
    expect(statuses.at(-1)).toBe("unavailable");
    expect(serverErrors).toEqual(["tmux attach failed"]);
    const d = MockWebSocket.instances.length;
    vi.advanceTimersByTime(0);
    expect(MockWebSocket.instances.length).toBe(d);
  });

  it("first connect dials without seed opt-out and sets binaryType (seed)", () => {
    connect();
    expect(MockWebSocket.instances[0].url).not.toContain("seed=0");
    expect(sock().binaryType).toBe("arraybuffer");
  });

  it("second dial while first still CONNECTING closes prior socket and avoids double onOpen", () => {
    let opens = 0;
    connection = connectTaskTerminal("test-handle", {
      onOutput: () => {},
      onServerError: () => {},
      onStatus: (s) => statuses.push(s),
      onOpen: () => {
        opens += 1;
      },
    });
    const first = MockWebSocket.instances[0];
    let closed = false;
    first.close = () => {
      closed = true;
      first.readyState = 3;
    };
    connection.reconnectNow();
    expect(MockWebSocket.instances).toHaveLength(2);
    expect(closed).toBe(true);
    first.readyState = MockWebSocket.OPEN;
    first.fire("open");
    expect(opens).toBe(0);
    openSock(MockWebSocket.instances[1]);
    expect(opens).toBe(1);
  });

  it("superseded socket close does not schedule another reconnect", () => {
    connect();
    const first = openSock();
    connection.reconnectNow();
    const d = MockWebSocket.instances.length;
    first.fire("close");
    vi.advanceTimersByTime(60_000);
    expect(MockWebSocket.instances.length).toBe(d);
  });

  it("visible auto-reconnect dials immediately then backs off on repeat", async () => {
    connect();
    const s = openSock();
    vi.advanceTimersByTime(1000);
    s.fire("close");
    expect(statuses.at(-1)).toBe("reconnecting");
    const d = MockWebSocket.instances.length;
    vi.advanceTimersByTime(0);
    expect(MockWebSocket.instances.length).toBe(d + 1);
    expect(sock().url).toContain("seed=0");
    expect(sock().url).toMatch(/client=[A-Za-z0-9_-]+/);

    connection.dispose();
    renewBrowserSession.mockRejectedValue(new Error("offline"));
    connect();
    openSock();
    vi.advanceTimersByTime(1000);
    sock().fire("close");
    vi.advanceTimersByTime(0);
    sock().fire("close");
    await vi.advanceTimersByTimeAsync(0);
    const later = MockWebSocket.instances.length;
    vi.advanceTimersByTime(1999);
    expect(MockWebSocket.instances.length).toBe(later);
    vi.advanceTimersByTime(1);
    expect(MockWebSocket.instances.length).toBe(later + 1);
  });

  it("stable client ids across redials and distinct controllers", () => {
    connect();
    const a = clientId(sock().url);
    expect(a).toBeTruthy();
    openSock().fire("close");
    vi.advanceTimersByTime(0);
    expect(clientId(sock().url)).toBe(a);
    const other = connectTaskTerminal("test-handle", {
      onOutput: () => {},
      onServerError: () => {},
      onStatus: () => {},
      onOpen: () => {},
    });
    const b = clientId(sock().url);
    other.dispose();
    expect(b).toBeTruthy();
    expect(b).not.toBe(a);
  });

  it("seed=0 reconnect after backoff, hidden visibility, and foreground visibility (seed)", () => {
    const calls: Array<{ isReconnect: boolean; seeded: boolean }> = [];
    connect({ onOpen: (r, s) => calls.push({ isReconnect: r, seeded: s }) });
    openSock().fire("close");
    vi.advanceTimersByTime(1000);
    expect(MockWebSocket.instances[1].url).toContain("seed=0");
    openSock(MockWebSocket.instances[1]);
    expect(calls[1]).toEqual({ isReconnect: true, seeded: false });
    connection.dispose();

    connect();
    const hidden = openSock();
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    hidden.fire("close");
    expect(statuses.at(-1)).toBe("reconnecting");
    const d = MockWebSocket.instances.length;
    vi.advanceTimersByTime(60_000);
    expect(MockWebSocket.instances.length).toBe(d);
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(MockWebSocket.instances.length).toBe(d + 1);
    expect(sock().url).toContain("seed=0");
    connection.dispose();

    calls.length = 0;
    connect({ onOpen: (r, s) => calls.push({ isReconnect: r, seeded: s }) });
    openSock().fire("close");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(MockWebSocket.instances.at(-1)!.url).toContain("seed=0");
    openSock();
    expect(calls.at(-1)).toEqual({ isReconnect: true, seeded: false });
  });

  it("manual reconnectNow retries from unavailable with a full seed (seed)", async () => {
    const calls: Array<{ isReconnect: boolean; seeded: boolean }> = [];
    connect({ onOpen: (r, s) => calls.push({ isReconnect: r, seeded: s }) });
    await latchUnavailable();
    const d = MockWebSocket.instances.length;
    connection.reconnectNow();
    expect(statuses.at(-1)).toBe("connecting");
    expect(MockWebSocket.instances.length).toBeGreaterThan(d);
    const s = sock();
    expect(s.url).not.toContain("seed=0");
    expect(s.url).toMatch(/client=[A-Za-z0-9_-]+/);
    openSock(s);
    expect(calls.at(-1)?.seeded).toBe(true);
  });

  it("decodes inbound frames and emits resize JSON", async () => {
    const arrayOut: string[] = [];
    connectOpen(arrayOut);
    fireBin(sock(), new TextEncoder().encode("λ binary"));
    await Promise.resolve();
    await Promise.resolve();
    expect(arrayOut).toEqual(["λ binary"]);
    connection.dispose();

    const blobOut: string[] = [];
    connectOpen(blobOut);
    sock().fire("message", new MessageEvent("message", {
      data: new Blob([new TextEncoder().encode("blob pty")]),
    }));
    await vi.waitFor(() => expect(blobOut).toEqual(["blob pty"]));
    connection.dispose();

    const legacyOut: string[] = [];
    connectOpen(legacyOut);
    sock().fire("message", new MessageEvent("message", {
      data: JSON.stringify({ type: "output", data: btoa("legacy ok") }),
    }));
    await Promise.resolve();
    expect(legacyOut).toEqual(["legacy ok"]);
    connection.dispose();

    serverErrors.length = 0;
    connectOpen();
    sock().fire("message", new MessageEvent("message", {
      data: JSON.stringify({ type: "error", error: "attach boom" }),
    }));
    await Promise.resolve();
    expect(serverErrors).toEqual(["attach boom"]);

    const sent: unknown[] = [];
    sock().send = (d) => sent.push(d);
    connection.sendResize(120, 40);
    expect(sent).toHaveLength(1);
    expect(typeof sent[0]).toBe("string");
    expect(JSON.parse(String(sent[0]))).toEqual({ type: "resize", cols: 120, rows: 40 });
  });

  it("preserves unicode streaming, chunking, and burst output over binary frames", async () => {
    const out: string[] = [];
    const s = connectOpen(out);
    const bytes = new TextEncoder().encode("👋");
    fireBin(s, bytes.subarray(0, 2));
    fireBin(s, bytes.subarray(2));
    await vi.waitFor(() => expect(out.join("")).toBe("👋"));

    out.length = 0;
    const corpus =
      "ASCII😀e\u0301漢\x1b[31mRED\x1b[0m\x1b[2Kcarriage\rreturnline\nbreakcrlf\r\nend";
    for (const segment of [
      "ASCII", "😀", "e\u0301", "漢", "\x1b[31mRED\x1b[0m\x1b[2K",
      "carriage\rreturn", "line\nbreak", "crlf\r\nend",
    ]) fireBin(s, new TextEncoder().encode(segment));
    await vi.waitFor(() => expect(out.join("")).toBe(corpus));

    const capture = (sent: Uint8Array[]) => {
      sock().send = (data: unknown) => {
        const view = data as Uint8Array;
        const copy = new Uint8Array(view.byteLength);
        copy.set(new Uint8Array(view.buffer, view.byteOffset, view.byteLength));
        sent.push(copy);
      };
    };
    const small: Uint8Array[] = [];
    capture(small);
    connection.sendInput("small");
    expect(small).toHaveLength(1);
    expect(new TextDecoder().decode(small[0])).toBe("small");

    const large: Uint8Array[] = [];
    capture(large);
    const payload = `${"x".repeat(4095)}λ${"y".repeat(100)}`;
    const expected = new TextEncoder().encode(payload);
    connection.sendInput(payload);
    expect(large.length).toBeGreaterThan(1);
    for (const frame of large) expect(frame.byteLength).toBeLessThanOrEqual(4096);
    const total = large.reduce((n, f) => n + f.byteLength, 0);
    expect(total).toBe(expected.byteLength);
    const reassembled = new Uint8Array(total);
    let offset = 0;
    for (const frame of large) {
      reassembled.set(frame, offset);
      offset += frame.byteLength;
    }
    expect(Array.from(reassembled)).toEqual(Array.from(expected));
    expect(new TextDecoder().decode(reassembled)).toBe(payload);

    out.length = 0;
    const burst = Array.from({ length: 100 }, (_, i) => `chunk-${String(i).padStart(3, "0")}`);
    const bulk = "L".repeat(128 * 1024);
    const joined = burst.join("") + bulk;
    for (const chunk of burst) fireBin(s, new TextEncoder().encode(chunk));
    fireBin(s, new TextEncoder().encode(bulk));
    await vi.waitFor(() => expect(out.join("")).toBe(joined));
    expect(out.join("").length).toBe(joined.length);
  });
});