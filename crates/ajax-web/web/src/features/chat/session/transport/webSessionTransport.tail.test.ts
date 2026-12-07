import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { snapshotJson, eventJson } from "./fixtures";
import { sessionSocketUrl } from "./commands";
import {
  connectWebSessionTransport,
  parseServerFrame,
  type WebSessionTransportCallbacks,
  type WebSessionTransportPlatform,
  type WebSessionSocket,
} from "./public";

const OPEN_READY_STATE = 1;

type Listener = (event: Event | MessageEvent) => void;

function fakeSocket(): WebSessionSocket & {
  sent: string[];
  emit(type: string, event?: Event | MessageEvent): void;
} {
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

function platformFor(socket: ReturnType<typeof fakeSocket>): WebSessionTransportPlatform {
  return { openSocket: vi.fn(() => socket) };
}

function transportCallbacks(): WebSessionTransportCallbacks {
  return { onReady: vi.fn(), onEvent: vi.fn(), onClosed: vi.fn() };
}

function emitTailSnapshot(socket: ReturnType<typeof fakeSocket>): void {
  const tail = [];
  for (let cursor = 100; cursor < 105; cursor += 1) {
    tail.push(JSON.parse(eventJson(cursor, { type: "message", role: "agent", text: `tail-${cursor}` })));
  }
  socket.readyState = OPEN_READY_STATE;
  socket.emit("message", {
    data: JSON.stringify({
      type: "snapshot",
      protocolVersion: 2,
      cursor: 105,
      model: "auto",
      turnState: "idle",
      reset: true,
      transcriptFrom: 100,
      transcript: tail,
    }),
  } as MessageEvent);
}

function connectWithSnapshotConsumer(
  openSocket: ReturnType<typeof vi.fn>,
  model?: string,
  cursor?: number,
): void {
  connectWebSessionTransport(
    "web/fix-login",
    { ...transportCallbacks(), onSnapshot: vi.fn() },
    { openSocket },
    model,
    cursor,
  );
}

describe("connectWebSessionTransport tail snapshots", () => {
  beforeEach(() => sessionStorage.clear());
  afterEach(() => vi.restoreAllMocks());

  it("#1301 tail snapshot discards every replay envelope below the snapshot cursor", () => {
    const socket = fakeSocket();
    const onSnapshot = vi.fn();
    const onCursorAdvance = vi.fn();
    const cbs = { ...transportCallbacks(), onSnapshot, onCursorAdvance };
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    emitTailSnapshot(socket);
    expect(onSnapshot).toHaveBeenCalledWith(
      expect.objectContaining({ cursor: 105, transcriptFrom: 100 }),
    );
    expect(cbs.onEvent).not.toHaveBeenCalled();
    for (let cursor = 0; cursor < 105; cursor += 1) {
      socket.emit("message", {
        data: eventJson(cursor, { type: "message", role: "agent", text: `replay-${cursor}` }),
      } as MessageEvent);
    }
    expect(cbs.onEvent).not.toHaveBeenCalled();
    socket.emit("message", {
      data: eventJson(105, { type: "message", role: "agent", text: "Live", itemId: "live" }),
    } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledTimes(1);
    expect(cbs.onEvent).toHaveBeenLastCalledWith(expect.objectContaining({ type: "message", text: "Live" }));
    expect(onCursorAdvance).toHaveBeenLastCalledWith(106);
    transport.dispose();
  });

  it("#1301 tail snapshot still delivers socket-local error frames at cursor 0", () => {
    const socket = fakeSocket();
    const cbs = { ...transportCallbacks(), onSnapshot: vi.fn() };
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    emitTailSnapshot(socket);
    const error = { type: "error" as const, message: "prompt queue is full" };
    socket.emit("message", { data: eventJson(0, error) } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledTimes(1);
    expect(cbs.onEvent).toHaveBeenLastCalledWith(error);
    transport.dispose();
  });

  it("#1301 acknowledges a prompt_accepted below the floor without delivering it", () => {
    const socket = fakeSocket();
    const cbs = { ...transportCallbacks(), onSnapshot: vi.fn() };
    const transport = connectWebSessionTransport("web/fix-login", cbs, platformFor(socket));
    socket.readyState = OPEN_READY_STATE;
    socket.emit("message", { data: snapshotJson({ cursor: 5 }) } as MessageEvent);
    const id = transport.sendPrompt("Stale ack");
    expect(id).not.toBe("");
    emitTailSnapshot(socket);
    vi.mocked(cbs.onEvent).mockClear();
    socket.emit("message", {
      data: eventJson(3, { type: "prompt_accepted", clientMessageId: id }),
    } as MessageEvent);
    expect(cbs.onEvent).not.toHaveBeenCalledWith(expect.objectContaining({ type: "prompt_accepted" }));
    expect(sessionStorage.getItem("ajax.web.session.outbox.web%2Ffix-login")).toBeNull();
    socket.emit("message", {
      data: eventJson(105, { type: "message", role: "agent", text: "Live" }),
    } as MessageEvent);
    expect(cbs.onEvent).toHaveBeenCalledTimes(1);
    transport.dispose();
  });

  it("uses snapshotTail on reconnect when a snapshot consumer is registered", () => {
    const socket = fakeSocket();
    const openSocket = vi.fn(() => socket);
    connectWithSnapshotConsumer(openSocket, "composer-2.5", 4);
    expect(openSocket).toHaveBeenCalledWith(
      expect.stringContaining("model=composer-2.5&cursor=4&snapshotTail=1"),
    );

    const cursorOnly = fakeSocket();
    const openCursorOnly = vi.fn(() => cursorOnly);
    connectWithSnapshotConsumer(openCursorOnly, undefined, 7);
    expect(openCursorOnly).toHaveBeenCalledWith(expect.stringContaining("cursor=7&snapshotTail=1"));
    expect(openCursorOnly).not.toHaveBeenCalledWith(expect.stringContaining("model="));

    const bare = fakeSocket();
    const openBare = vi.fn(() => bare);
    connectWithSnapshotConsumer(openBare);
    expect(openBare).toHaveBeenCalledWith(
      expect.stringContaining("/api/tasks/web%2Ffix-login/session?snapshotTail=1"),
    );
  });

  it("omits snapshotTail when no snapshot consumer is registered", () => {
    const socket = fakeSocket();
    const openSocket = vi.fn(() => socket);
    connectWebSessionTransport(
      "web/fix-login",
      transportCallbacks(),
      { openSocket },
      "composer-2.5",
      4,
    );
    expect(openSocket).toHaveBeenCalledWith(expect.stringContaining("model=composer-2.5&cursor=4"));
    expect(openSocket).not.toHaveBeenCalledWith(expect.stringContaining("snapshotTail"));
  });
});

describe("parseServerFrame tail snapshots", () => {
  const tailBase = {
    type: "snapshot" as const,
    protocolVersion: 2,
    cursor: 105,
    model: "auto",
    turnState: "idle" as const,
    reset: true,
    transcriptFrom: 100,
    transcript: [
      JSON.parse(eventJson(100, { type: "message", role: "user", text: "Question" })),
      JSON.parse(eventJson(104, { type: "message", role: "agent", text: "Answer" })),
    ],
  };

  it("parses chronological reset transcripts and well-formed event variants", () => {
    const transcript = [
      JSON.parse(eventJson(3, { type: "message", role: "user", text: "Question" })),
      JSON.parse(eventJson(4, { type: "message", role: "agent", text: "Answer" })),
    ];
    const snapshot = {
      type: "snapshot", protocolVersion: 2, cursor: 5, model: "auto", turnState: "idle", reset: true, transcript,
    };
    expect(parseServerFrame(JSON.stringify(snapshot))).toEqual({
      kind: "snapshot",
      snapshot: expect.objectContaining({
        reset: true,
        transcript: [
          { cursor: 3, event: { type: "message", role: "user", text: "Question" } },
          { cursor: 4, event: { type: "message", role: "agent", text: "Answer" } },
        ],
      }),
    });
    expect(parseServerFrame(JSON.stringify({ ...snapshot, reset: false }))).toBeNull();
    expect(parseServerFrame(JSON.stringify({ ...snapshot, transcript: [transcript[1], transcript[0]] }))).toBeNull();
    expect(parseServerFrame(snapshotJson({ model: "auto" }))).toEqual({
      kind: "snapshot",
      snapshot: expect.objectContaining({ model: "auto", turnState: "idle" }),
    });
    expect(parseServerFrame(eventJson(0, {
      type: "message", role: "agent", text: "Hi", itemId: "i1", messageId: "m1",
    }))).toEqual({
      kind: "event", cursor: 0,
      event: { type: "message", role: "agent", text: "Hi", itemId: "i1", messageId: "m1" },
    });
    expect(parseServerFrame(eventJson(0, { type: "prompt_accepted", clientMessageId: "c1" }))).toEqual({
      kind: "event", cursor: 0, event: { type: "prompt_accepted", clientMessageId: "c1" },
    });
    expect(parseServerFrame(eventJson(0, {
      type: "tool_call", callId: "t1", title: "Read", kind: "read", status: "completed",
    }))).toMatchObject({ kind: "event", event: { type: "tool_call", callId: "t1" } });
    expect(parseServerFrame(eventJson(0, { type: "permission_request", requestId: "p1" }))).toEqual({
      kind: "event", cursor: 0, event: { type: "permission_request", requestId: "p1" },
    });
    expect(parseServerFrame(eventJson(0, {
      type: "elicitation_request", requestId: "e1", message: "Pick env",
      schema: { type: "object", properties: {} },
    }))).toEqual({
      kind: "event", cursor: 0,
      event: {
        type: "elicitation_request", requestId: "e1", message: "Pick env",
        schema: { type: "object", properties: {} },
      },
    });
    expect(parseServerFrame(eventJson(0, { type: "error", message: "nope" }))).toEqual({
      kind: "event", cursor: 0, event: { type: "error", message: "nope" },
    });
    expect(parseServerFrame(JSON.stringify({
      type: "event", protocolVersion: 2, cursor: 7, payload: { type: "usage_reset" },
    }))).toEqual({ kind: "event", cursor: 7, event: { type: "usage_reset" } });
    const turnUsage = parseServerFrame(eventJson(0, { type: "turn_usage", inputTokens: 12, totalTokens: 12 }));
    expect(turnUsage).toBeNull();
    expect(turnUsage).toEqual(parseServerFrame(eventJson(0, { type: "unknown", inputTokens: 12 })));
  });

  it("exposes agentPending only when it is boolean true", () => {
    const base = {
      type: "snapshot" as const, protocolVersion: 2, cursor: 5,
      model: "auto", turnState: "idle" as const, reset: false,
    };
    expect(parseServerFrame(JSON.stringify({ ...base, agentPending: true }))).toEqual({
      kind: "snapshot",
      snapshot: expect.objectContaining({ agentPending: true }),
    });
  });

  it.each([false, "true", 1, null, undefined])("omits agentPending for %s", (value) => {
    const base = {
      type: "snapshot" as const, protocolVersion: 2, cursor: 5,
      model: "auto", turnState: "idle" as const, reset: false,
    };
    expect(parseServerFrame(JSON.stringify({ ...base, agentPending: value }))).toEqual({
      kind: "snapshot",
      snapshot: expect.not.objectContaining({ agentPending: expect.anything() }),
    });
  });

  it("accepts a valid tail snapshot with transcriptFrom and exposes it on the frame", () => {
    expect(parseServerFrame(JSON.stringify(tailBase))).toEqual({
      kind: "snapshot",
      snapshot: expect.objectContaining({ cursor: 105, transcriptFrom: 100 }),
    });
  });

  it.each([
    { transcript: undefined },
    { transcriptFrom: 101 },
    { transcriptFrom: 106 },
    { transcriptFrom: -1 },
    { transcriptFrom: 2.5 },
  ])("rejects bad transcriptFrom values %#", (overrides) => {
    expect(parseServerFrame(JSON.stringify({ ...tailBase, ...overrides }))).toBeNull();
  });

  it("accepts legacy tail snapshots without transcriptFrom", () => {
    expect(parseServerFrame(JSON.stringify({ ...tailBase, transcriptFrom: undefined }))).toEqual({
      kind: "snapshot",
      snapshot: expect.not.objectContaining({ transcriptFrom: expect.anything() }),
    });
  });

  it("accepts a valid transcriptFloor and exposes it on the snapshot", () => {
    expect(parseServerFrame(JSON.stringify({ ...tailBase, transcriptFloor: 50 }))).toEqual({
      kind: "snapshot",
      snapshot: expect.objectContaining({ cursor: 105, transcriptFrom: 100, transcriptFloor: 50 }),
    });
  });

  it.each([
    { transcript: undefined },
    { transcriptFloor: 101 },
    { transcriptFloor: -1 },
    { transcriptFloor: 2.5 },
    { transcriptFloor: "50" },
  ])("rejects invalid transcriptFloor %#", (overrides) => {
    expect(parseServerFrame(JSON.stringify({ ...tailBase, transcriptFloor: 50, ...overrides }))).toBeNull();
  });

  it("omits transcriptFloor for legacy snapshots without the field", () => {
    expect(parseServerFrame(JSON.stringify({ ...tailBase, transcriptFloor: undefined }))).toEqual({
      kind: "snapshot",
      snapshot: expect.not.objectContaining({ transcriptFloor: expect.anything() }),
    });
  });

  it.each([
    "not json",
    JSON.stringify({ type: "message", role: "agent" }),
    JSON.stringify({ type: "prompt_accepted" }),
    JSON.stringify({ type: "tool_call", callId: "t1", title: "x" }),
    JSON.stringify({ type: "permission_request" }),
    JSON.stringify({ type: "error" }),
    JSON.stringify({ type: "unknown" }),
    JSON.stringify({ type: "snapshot", protocolVersion: 1 }),
  ])("drops invalid JSON and variants missing required fields %#", (frame) => {
    expect(parseServerFrame(frame)).toBeNull();
  });
});

describe("sessionSocketUrl", () => {
  it("omits snapshotTail by default and with false", () => {
    const base = sessionSocketUrl("web/fix-login", "composer-2.5", 4);
    expect(base).toContain("model=composer-2.5&cursor=4");
    expect(base).not.toContain("snapshotTail");
    expect(sessionSocketUrl("web/fix-login", "composer-2.5", 4, false)).toBe(base);
  });

  it("appends snapshotTail=1 after model and cursor only when true", () => {
    expect(sessionSocketUrl("web/fix-login", "composer-2.5", 4, true)).toContain(
      "model=composer-2.5&cursor=4&snapshotTail=1",
    );
    expect(sessionSocketUrl("web/fix-login", undefined, undefined, true)).toContain("?snapshotTail=1");
  });
});