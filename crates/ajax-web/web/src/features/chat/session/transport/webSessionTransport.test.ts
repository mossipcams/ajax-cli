import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";

vi.mock("./contracts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./contracts")>();
  return { ...actual, MAX_FRAME_BYTES: 8192 };
});

import { snapshotJson, eventJson } from "./fixtures";
import { MAX_QUEUED_PROMPTS } from "./contracts";
import {
  connectWebSessionTransport,
  PROMPT_TOO_LONG,
  MAX_FRAME_BYTES,
  type WebSessionTransportCallbacks,
  type WebSessionTransportPlatform,
  type WebSessionSocket,
} from "./public";



const OPEN_READY_STATE = 1;

type Listener = (event: Event | MessageEvent) => void;

type FakeSocket = WebSessionSocket & {
  sent: string[];
  emit(type: string, event?: Event | MessageEvent): void;
};

function fakeSocket(): FakeSocket {
  const listeners = new Map<string, Set<Listener>>();
  const socket = {
    readyState: 0,
    sent: [] as string[],
    send(data: string) {
      this.sent.push(data);
    },
    close: vi.fn(),
    addEventListener(type: string, listener: Listener) {
      const set = listeners.get(type) ?? new Set<Listener>();
      set.add(listener);
      listeners.set(type, set);
    },
    removeEventListener(type: string, listener: Listener) {
      listeners.get(type)?.delete(listener);
    },
    emit(type: string, event: Event | MessageEvent = new Event(type)) {
      for (const listener of listeners.get(type) ?? []) listener(event);
    },
  };
  return socket;
}

function platformFor(socket: FakeSocket): WebSessionTransportPlatform {
  return { openSocket: vi.fn(() => socket) };
}

function transportCallbacks(): WebSessionTransportCallbacks {
  return {
    onReady: vi.fn(),
    onEvent: vi.fn(),
    onClosed: vi.fn(),
  };
}

function parsed(socket: FakeSocket): unknown[] {
  return socket.sent.map((payload) => JSON.parse(payload));
}

function ready(socket: FakeSocket, snapshot = snapshotJson()): void {
  socket.readyState = OPEN_READY_STATE;
  socket.emit("message", { data: snapshot } as MessageEvent);
}

function hasPrompt(socket: FakeSocket): boolean {
  return socket.sent.some((payload) => {
    try {
      return JSON.parse(payload).type === "prompt";
    } catch {
      return false;
    }
  });
}

describe("connectWebSessionTransport", () => {
  beforeEach(() => sessionStorage.clear());
  afterEach(() => vi.restoreAllMocks());

  it("opens the task session websocket and handles ready + prompt", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const openSocket = vi.fn(() => socket);
    const transport = connectWebSessionTransport("web/fix-login", cbs, { openSocket }, "composer-2.5");
    expect(openSocket).toHaveBeenCalledWith(
      expect.stringContaining("/api/tasks/web%2Ffix-login/session?model=composer-2.5"),
    );
    socket.readyState = OPEN_READY_STATE;
    socket.emit("open");
    socket.emit("message", { data: snapshotJson({ model: "composer-2.5", turnState: "busy" }) } as MessageEvent);
    expect(cbs.onReady).toHaveBeenCalledWith("composer-2.5");
    expect(cbs.onEvent).toHaveBeenCalledWith({
      type: "ready", model: "composer-2.5", busy: true, reset: false,
    });
    transport.sendPrompt("Ship it");
    expect(parsed(socket)).toContainEqual(expect.objectContaining({ type: "prompt", text: "Ship it" }));
    socket.emit("message", {
      data: eventJson(0, { type: "message", role: "agent", text: "On it", itemId: "i1" }),
    } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledWith({
      type: "message", role: "agent", text: "On it", itemId: "i1",
    });
    transport.setConfigOption("model", "composer-2.5");
    expect(socket.sent).toContainEqual(
      JSON.stringify({ type: "set_config_option", configId: "model", value: "composer-2.5" }),
    );
    transport.dispose();
    expect(socket.close).toHaveBeenCalled();
  });

  it.each([
    {
      label: "omits ?model= from the reconnect URL unless a model is pinned",
      assert: (openSocket: ReturnType<typeof vi.fn>) => {
        expect(openSocket).toHaveBeenCalledWith(
          expect.stringMatching(/\/api\/tasks\/web%2Ffix-login\/session$/),
        );
        expect(openSocket).not.toHaveBeenCalledWith(expect.stringContaining("?model="));
      },
    },
    {
      label: "in-page reconnect supplies resume cursor as next-to-read",
      assert: (openSocket: ReturnType<typeof vi.fn>) => {
        expect(openSocket).toHaveBeenCalledWith(expect.stringContaining("cursor=2"));
      },
      cursor: 2,
    },
    {
      label: "cold attach omits cursor even when sessionStorage holds a legacy value",
      assert: (openSocket: ReturnType<typeof vi.fn>) => {
        expect(openSocket).not.toHaveBeenCalledWith(expect.stringContaining("cursor="));
        expect(sessionStorage.getItem("ajax.web.session.cursor.web%2Ffix-login")).toBeNull();
      },
      legacyCursor: true,
    },
  ])("$label", ({ assert, cursor, legacyCursor }) => {
    if (legacyCursor) sessionStorage.setItem("ajax.web.session.cursor.web%2Ffix-login", "2");
    const openSocket = vi.fn(() => fakeSocket());
    connectWebSessionTransport("web/fix-login", transportCallbacks(), { openSocket }, undefined, cursor);
    assert(openSocket);
  });

  it("calls onClosed once when error is followed by close", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    socket.emit("error");
    socket.emit("close");
    expect(cbs.onClosed).toHaveBeenCalledOnce();
  });

  it("clears pre-ready pending prompts when the socket fails to open", async () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    transport.sendPrompt("Queued");
    socket.emit("error");
    await Promise.resolve();
    expect(cbs.onEvent).toHaveBeenCalledWith({
      type: "error",
      message: "Session WebSocket failed to open",
    });
    ready(socket);
    expect(socket.sent).not.toContainEqual(JSON.stringify({ type: "prompt", text: "Queued" }));
    transport.dispose();
  });

  it.each([
    {
      snapshot: snapshotJson({ pendingPermission: { requestId: "p1", title: "Run tests?" } }),
      events: [
        expect.objectContaining({ type: "ready", reset: false }),
        { type: "permission_request", requestId: "p1", title: "Run tests?" },
      ],
    },
    {
      snapshot: snapshotJson({
        pendingElicitation: {
          requestId: "e1",
          message: "Pick env",
          schema: { type: "object", properties: {} },
        },
      }),
      events: [{
        type: "elicitation_request",
        requestId: "e1",
        message: "Pick env",
        schema: { type: "object", properties: {} },
      }],
    },
  ])("applies pending snapshot payloads %#", ({ snapshot, events }) => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    ready(socket, snapshot);
    for (const event of events) expect(cbs.onEvent).toHaveBeenCalledWith(event);
    transport.dispose();
  });

  it("sends elicitation accept with content", () => {
    const socket = fakeSocket();
    socket.readyState = OPEN_READY_STATE;
    const transport = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(socket));
    transport.respondElicitation("e1", "accept", { target: "staging" });
    expect(JSON.parse(String(socket.sent[0]))).toEqual({
      type: "elicitation",
      requestId: "e1",
      action: "accept",
      content: { target: "staging" },
    });
    transport.dispose();
  });

  it("drops malformed event frames without dispatching them", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    socket.readyState = OPEN_READY_STATE;
    socket.emit("message", {
      data: JSON.stringify({
        type: "event", protocolVersion: 2, cursor: 0,
        payload: { type: "message", role: "agent" },
      }),
    } as MessageEvent);
    expect(cbs.onEvent).not.toHaveBeenCalled();
    ready(socket);
    expect(cbs.onEvent).toHaveBeenCalledTimes(1);
    transport.dispose();
  });

  it("queues prompts until ready", () => {
    const socket = fakeSocket();
    const transport = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(socket));
    transport.sendPrompt("First");
    expect(socket.sent).toHaveLength(0);
    ready(socket);
    expect(parsed(socket)).toContainEqual(expect.objectContaining({ type: "prompt", text: "First" }));
    transport.dispose();
  });

  it("assigns prompt ids and handles host acceptance acknowledgements", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket), "auto");
    ready(socket);
    transport.sendPrompt("Ship it");
    const prompt = JSON.parse(socket.sent.at(-1) ?? "{}") as Record<string, unknown>;
    expect(prompt).toMatchObject({ type: "prompt", text: "Ship it" });
    expect(typeof prompt.clientMessageId).toBe("string");
    socket.emit("message", {
      data: eventJson(1, { type: "prompt_accepted", clientMessageId: prompt.clientMessageId as string }),
    } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledWith({
      type: "prompt_accepted",
      clientMessageId: prompt.clientMessageId,
    });
    transport.dispose();
  });

  it("#1223 rejects the newest prompt when the outbox is full without dropping queued prompts", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    const prompts = Array.from({ length: MAX_QUEUED_PROMPTS }, (_, i) => ({
      type: "prompt",
      text: `Queued ${i}`,
      clientMessageId: transport.sendPrompt(`Queued ${i}`),
    }));
    const outboxKey = "ajax.web.session.outbox.web%2Ffix-login";
    const persisted = sessionStorage.getItem(outboxKey);
    const overflowError = {
      type: "error",
      message: "The prompt queue is full. Wait for a pending message to be accepted and try again.",
    };
    expect(JSON.parse(persisted ?? "[]")).toHaveLength(MAX_QUEUED_PROMPTS);
    expect(transport.sendPrompt("Overflow before ready")).toBe("");
    expect(cbs.onEvent).toHaveBeenLastCalledWith(overflowError);
    expect(sessionStorage.getItem(outboxKey)).toBe(persisted);
    ready(socket);
    expect(parsed(socket)).toEqual(prompts);
    expect(transport.sendPrompt("Overflow after ready")).toBe("");
    expect(cbs.onEvent).toHaveBeenLastCalledWith(overflowError);
    expect(parsed(socket)).toEqual(prompts);
    transport.dispose();
  });

  it("retries an unacknowledged prompt on a new transport", () => {
    const firstSocket = fakeSocket();
    const first = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(firstSocket));
    ready(firstSocket);
    first.sendPrompt("Retry me");
    const firstPrompt = JSON.parse(firstSocket.sent.at(-1) ?? "{}") as Record<string, string>;
    first.dispose();
    const secondSocket = fakeSocket();
    const second = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(secondSocket));
    ready(secondSocket);
    expect(JSON.parse(secondSocket.sent.at(-1) ?? "{}")).toEqual({
      type: "prompt",
      text: "Retry me",
      clientMessageId: firstPrompt.clientMessageId,
    });
    second.dispose();
  });

  it("sendCancel, sendClear, and pre-ready queue rules", () => {
    const socket = fakeSocket();
    const transport = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(socket));
    ready(socket);
    transport.sendCancel(true);
    expect(socket.sent).toContainEqual(JSON.stringify({ type: "cancel", keepQueue: true }));
    transport.sendCancel();
    expect(socket.sent).toContainEqual(JSON.stringify({ type: "cancel" }));
    transport.sendClear();
    expect(socket.sent).toContainEqual(JSON.stringify({ type: "clear" }));
    transport.dispose();

    const pre = fakeSocket();
    const queued = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(pre));
    queued.sendPrompt("Queued");
    queued.sendClear();
    queued.sendCancel();
    ready(pre);
    expect(hasPrompt(pre)).toBe(false);

    const keep = fakeSocket();
    const keepQueue = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(keep));
    keepQueue.sendPrompt("Queued");
    keepQueue.sendCancel(true);
    ready(keep);
    expect(parsed(keep)).toContainEqual(expect.objectContaining({ type: "prompt", text: "Queued" }));
    keepQueue.dispose();
  });

  it("withdrawQueuedPrompt removes the outbox row and sends an empty host withdraw", () => {
    const socket = fakeSocket();
    const transport = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(socket));
    ready(socket);
    const id = transport.sendPrompt("Queued");
    expect(id).not.toBe("");
    transport.withdrawQueuedPrompt(id);
    expect(parsed(socket)).toContainEqual(
      expect.objectContaining({ type: "prompt", text: "", clientMessageId: id }),
    );
    transport.sendPrompt("After withdraw");
    expect(parsed(socket)).toContainEqual(
      expect.objectContaining({ type: "prompt", text: "After withdraw" }),
    );
    transport.dispose();
  });

  it("accepts a prompt larger than the former 4096-byte frame limit", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    const text = "x".repeat(5000);
    const id = transport.sendPrompt(text);
    expect(id).not.toBe("");
    expect(cbs.onEvent).not.toHaveBeenCalledWith({ type: "error", message: PROMPT_TOO_LONG });
    ready(socket);
    expect(parsed(socket)).toContainEqual(expect.objectContaining({ type: "prompt", text }));
    transport.dispose();
  });

  it("refuses a prompt too large for the host frame limit instead of queueing it", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    const id = transport.sendPrompt("x".repeat(MAX_FRAME_BYTES));
    expect(id).toBe("");
    expect(cbs.onEvent).toHaveBeenCalledWith({ type: "error", message: PROMPT_TOO_LONG });
    ready(socket);
    expect(socket.sent.filter((p) => p.includes('"type":"prompt"'))).toEqual([]);
    expect(sessionStorage.getItem("ajax.web.session.outbox.web%2Ffix-login")).toBeNull();
    transport.dispose();
  });

  it("sends image-only prompts with empty text and contentBlocks on the wire", () => {
    const socket = fakeSocket();
    const transport = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(socket));
    const blocks = [{ type: "image" as const, data: "aGVsbG8=", mimeType: "image/png" }];
    const id = transport.sendPrompt("", blocks);
    expect(id).not.toBe("");
    ready(socket);
    expect(parsed(socket)).toContainEqual(
      expect.objectContaining({ type: "prompt", text: "", contentBlocks: blocks }),
    );
    transport.dispose();
  });

  it("rejects truly empty prompts", () => {
    const transport = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(fakeSocket()));
    expect(transport.sendPrompt("   ")).toBe("");
    expect(transport.sendPrompt("", [])).toBe("");
    transport.dispose();
  });

  it("discards an already-poisoned oversized prompt from a stored outbox", () => {
    sessionStorage.setItem(
      "ajax.web.session.outbox.web%2Ffix-login",
      JSON.stringify([
        { text: "x".repeat(MAX_FRAME_BYTES), clientMessageId: "poison" },
        { text: "fine", clientMessageId: "keep" },
      ]),
    );
    const socket = fakeSocket();
    const transport = connectWebSessionTransport("web/fix-login", transportCallbacks(), platformFor(socket));
    ready(socket);
    const prompts = parsed(socket);
    expect(prompts).toContainEqual(expect.objectContaining({ clientMessageId: "keep" }));
    expect(prompts).not.toContainEqual(expect.objectContaining({ clientMessageId: "poison" }));
    transport.dispose();
  });

  it("advances next-to-read cursor via callback, not sessionStorage", () => {
    const socket = fakeSocket();
    let nextToRead: number | undefined;
    const transport = connectWebSessionTransport(
      "web/fix-login",
      { ...transportCallbacks(), onCursorAdvance: (cursor) => { nextToRead = cursor; } },
      platformFor(socket),
    );
    ready(socket, snapshotJson({ cursor: 5 }));
    expect(nextToRead).toBeUndefined();
    socket.emit("message", {
      data: eventJson(3, { type: "message", role: "agent", text: "tail", itemId: "i3" }),
    } as MessageEvent);
    expect(nextToRead).toBe(4);
    transport.dispose();
  });

  it("#1301 uses an inline reset transcript once and suppresses its compatibility replay", () => {
    const socket = fakeSocket();
    const onSnapshot = vi.fn();
    const onCursorAdvance = vi.fn();
    const cbs = { ...transportCallbacks(), onSnapshot, onCursorAdvance };
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    const first = JSON.parse(eventJson(0, { type: "message", role: "user", text: "Question", itemId: "u1" }));
    const second = JSON.parse(eventJson(1, { type: "message", role: "agent", text: "Answer", itemId: "a1" }));
    socket.readyState = OPEN_READY_STATE;
    socket.emit("message", {
      data: JSON.stringify({
        type: "snapshot", protocolVersion: 2, cursor: 2, model: "auto", turnState: "idle",
        reset: true, transcript: [first, second],
      }),
    } as MessageEvent);
    expect(onSnapshot).toHaveBeenCalledWith(expect.objectContaining({
      cursor: 2,
      transcript: [
        { cursor: 0, event: expect.objectContaining({ text: "Question" }) },
        { cursor: 1, event: expect.objectContaining({ text: "Answer" }) },
      ],
    }));
    expect(onCursorAdvance).toHaveBeenCalledWith(2);
    expect(cbs.onEvent).not.toHaveBeenCalled();
    socket.emit("message", { data: JSON.stringify(first) } as MessageEvent);
    socket.emit("message", { data: JSON.stringify(second) } as MessageEvent);
    expect(cbs.onEvent).not.toHaveBeenCalled();
    socket.emit("message", {
      data: eventJson(2, { type: "message", role: "agent", text: "Live", itemId: "a2" }),
    } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledTimes(1);
    expect(cbs.onEvent).toHaveBeenLastCalledWith(expect.objectContaining({ type: "message", text: "Live" }));
    expect(onCursorAdvance).toHaveBeenLastCalledWith(3);
    transport.dispose();
  });

  it("falls back to compatibility replay when no snapshot consumer is registered", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    const replay = JSON.parse(eventJson(0, { type: "message", role: "agent", text: "Answer", itemId: "a1" }));
    socket.readyState = OPEN_READY_STATE;
    socket.emit("message", {
      data: JSON.stringify({
        type: "snapshot", protocolVersion: 2, cursor: 1, model: "auto", turnState: "idle",
        reset: true, transcript: [replay],
      }),
    } as MessageEvent);
    socket.emit("message", { data: JSON.stringify(replay) } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenNthCalledWith(1, { type: "ready", model: "auto", busy: false, reset: true });
    expect(cbs.onEvent).toHaveBeenNthCalledWith(2, {
      type: "message", role: "agent", text: "Answer", itemId: "a1",
    });
    expect(cbs.onEvent).toHaveBeenNthCalledWith(3, { type: "ready", model: "auto", busy: false, reset: false });
    transport.dispose();
  });

  it("#1222 keeps socket-local errors from advancing the replay cursor", () => {
    const socket = fakeSocket();
    const cbs = { ...transportCallbacks(), onCursorAdvance: vi.fn() };
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    ready(socket, snapshotJson({ cursor: 1 }));
    const error = { type: "error" as const, message: "prompt queue is full" };
    socket.emit("message", { data: eventJson(0, error) } as MessageEvent);
    expect(cbs.onCursorAdvance).not.toHaveBeenCalled();
    expect(cbs.onEvent).toHaveBeenLastCalledWith(error);
    socket.emit("message", {
      data: eventJson(0, { type: "message", role: "agent", text: "Replay tail" }),
    } as MessageEvent);
    expect(cbs.onCursorAdvance).toHaveBeenLastCalledWith(1);
    expect(cbs.onEvent).toHaveBeenLastCalledWith({
      type: "ready", model: "auto", busy: false, reset: false,
    });
    socket.emit("message", { data: eventJson(7, { type: "error", message: "Durable turn failure" }) } as MessageEvent);
    expect(cbs.onCursorAdvance).toHaveBeenLastCalledWith(8);
    socket.emit("message", { data: eventJson(0, error) } as MessageEvent);
    expect(cbs.onCursorAdvance.mock.calls).toEqual([[1], [8]]);
    expect(cbs.onEvent).toHaveBeenLastCalledWith(error);
    transport.dispose();
  });

  it("#994 reapplies idle snapshot state after the replay tail", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    ready(socket, snapshotJson({ cursor: 3, model: "gpt-5.6-sol", turnState: "idle" }));
    socket.emit("message", {
      data: eventJson(1, { type: "prompt_accepted", clientMessageId: "historical" }),
    } as MessageEvent);
    socket.emit("message", {
      data: eventJson(2, {
        type: "message", role: "agent", text: "Historical tail", itemId: "i-history",
      }),
    } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenLastCalledWith({
      type: "ready", model: "gpt-5.6-sol", busy: false, reset: false,
    });
  });

  it("#994 does not reapply the snapshot to live events at its cursor", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    ready(socket, snapshotJson({ cursor: 3, turnState: "idle" }));
    socket.emit("message", {
      data: eventJson(3, {
        type: "message", role: "agent", text: "Live update", itemId: "i-live",
      }),
    } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledTimes(2);
    expect(cbs.onEvent).toHaveBeenLastCalledWith({
      type: "message", role: "agent", text: "Live update", itemId: "i-live",
    });
  });

  it("#1031 dispatches ready with reset when a later snapshot requests full replay", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    ready(socket);
    socket.emit("message", { data: snapshotJson({ reset: false, cursor: 2 }) } as MessageEvent);
    socket.emit("message", { data: snapshotJson({ reset: true, cursor: 5, model: "gpt-5.6-sol" }) } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledWith({
      type: "ready", model: "gpt-5.6-sol", busy: false, reset: true,
    });
  });

  it("#1031 replaces cached rows when cold attach advertises reset before replay tail", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    ready(socket, snapshotJson({ reset: true, cursor: 2 }));
    socket.emit("message", {
      data: eventJson(0, { type: "message", role: "agent", text: "Authoritative", itemId: "i-auth" }),
    } as MessageEvent);
    socket.emit("message", { data: eventJson(1, { type: "turn_end", stopReason: "end_turn" }) } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledWith(expect.objectContaining({ type: "ready", reset: true }));
    expect(cbs.onEvent).toHaveBeenCalledWith(
      expect.objectContaining({ type: "message", text: "Authoritative", itemId: "i-auth" }),
    );
  });

  it("incremental reconnect keeps reset false on a later snapshot", () => {
    const socket = fakeSocket();
    const cbs = transportCallbacks();
    connectWebSessionTransport("web/fix-login", cbs, platformFor(socket), undefined, 2);
    ready(socket, snapshotJson({ reset: false, cursor: 2 }));
    vi.mocked(cbs.onEvent).mockClear();
    socket.emit("message", {
      data: snapshotJson({ reset: false, cursor: 4, model: "gpt-5.6-sol" }),
    } as MessageEvent);
    expect(cbs.onEvent).not.toHaveBeenCalledWith(expect.objectContaining({ type: "ready", reset: true }));
  });
});
