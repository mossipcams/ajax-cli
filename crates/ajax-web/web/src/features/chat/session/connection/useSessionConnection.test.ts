import { renderHook, act } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import taskDetail from "@/fixtures/task-detail.json";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import * as webSessionTransport from "../transport/public";
import type { ChatSessionAction } from "../model";
import { initialChatSessionReducerState } from "../model";
import { reduceChatSession } from "../reducer";
import {
  connectionStateAllowsSend,
  initialConnectionState,
  type SessionConnectionState,
} from "./connectionState";
import { useSessionConnection } from "./useSessionConnection";

function hookOptions(overrides: Partial<Parameters<typeof useSessionConnection>[0]> = {}) {
  return {
    handle: "web/fix-login",
    dispatch: vi.fn(),
    detailRef: { current: null },
    transportRef: { current: undefined },
    connectionStateRef: { current: initialConnectionState() },
    everOpenedRef: { current: false },
    onActivity: vi.fn(),
    setConnectionState: vi.fn(),
    setEverOpened: vi.fn(),
    ...overrides,
  };
}

function mockTransport(): webSessionTransport.WebSessionTransport {
  return {
    sendPrompt: vi.fn(() => "prompt-1"),
    sendCancel: vi.fn(),
    setModel: vi.fn(),
    setConfigOption: vi.fn(),
    respondPermission: vi.fn(),
    dispose: vi.fn(),
  };
}

type ConnectHandler = (
  handle: string,
  callbacks: webSessionTransport.WebSessionTransportCallbacks,
  platform: unknown,
  model: string | undefined,
  resumeCursor: number | undefined,
) => webSessionTransport.WebSessionTransport | void;

function installConnect(onConnect?: ConnectHandler) {
  const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
  const transport = mockTransport();
  vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation(
    (handle, cb, platform, model, resumeCursor) => {
      callbacks.push(cb);
      return onConnect?.(handle, cb, platform, model, resumeCursor) ?? transport;
    },
  );
  return { callbacks, transport };
}

function mountConnection(overrides: Partial<Parameters<typeof useSessionConnection>[0]> = {}, onConnect?: ConnectHandler) {
  const dispatched: ChatSessionAction[] = [];
  const { callbacks, transport } = installConnect(onConnect);
  const { unmount } = renderHook(() =>
    useSessionConnection({
      ...hookOptions({ dispatch: (a) => dispatched.push(a) }),
      ...overrides,
    }),
  );
  return { callbacks, transport, dispatched, unmount };
}

function mountVisibleConnection() {
  vi.useFakeTimers();
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  const { callbacks } = installConnect();
  const { unmount } = renderHook(() => useSessionConnection(hookOptions()));
  return { callbacks, unmount };
}

describe("useSessionConnection", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
    localStorage.clear();
  });

  it("moves to starting on an agent-pending snapshot and to connected on the live ready", () => {
    const { callbacks } = installConnect();
    const states: SessionConnectionState[] = [];
    const { unmount } = renderHook(() =>
      useSessionConnection(hookOptions({ setConnectionState: (s) => states.push(s) })),
    );
    act(() => callbacks[0]?.onAgentPending?.());
    expect(states).toEqual(["connecting", "starting"]);
    expect(connectionStateAllowsSend("starting")).toBe(false);
    act(() => callbacks[0]?.onReady("auto"));
    expect(states).toEqual(["connecting", "starting", "connected"]);
    expect(connectionStateAllowsSend("connected")).toBe(true);
    unmount();
  });

  it("does not pass the localStorage model preference on reconnect (#910)", () => {
    vi.useFakeTimers();
    const models: (string | undefined)[] = [];
    const hostModels: string[] = [];
    const { callbacks } = installConnect((_h, cb, _p, model) => {
      models.push(model);
      cb.onReady(model ?? "auto");
    });
    const { unmount } = renderHook(() =>
      useSessionConnection({ ...hookOptions(), onSessionModel: (m) => hostModels.push(m) }),
    );
    act(() => callbacks[0]?.onClosed());
    act(() => vi.advanceTimersByTime(0));
    expect(models).toEqual([undefined, undefined]);
    expect(hostModels).toEqual(["auto", "auto"]);
    unmount();
  });

  it("reports host snapshot models through onSessionModel (#931)", () => {
    const hostModels: string[] = [];
    installConnect((_h, cb) => cb.onReady("gpt-5.6-sol-medium"));
    const { unmount } = renderHook(() =>
      useSessionConnection({ ...hookOptions(), onSessionModel: (m) => hostModels.push(m) }),
    );
    expect(hostModels).toEqual(["gpt-5.6-sol-medium"]);
    unmount();
  });

  it("coalesces streamed message chunks before dispatching", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const frameQueue: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      frameQueue.push(cb);
      return frameQueue.length;
    });
    vi.stubGlobal("cancelAnimationFrame", () => {});
    const { callbacks, dispatched, unmount } = mountConnection({}, (_h, cb, _p, model) => {
      cb.onReady(model ?? "auto");
    });
    const events = () => dispatched.filter((a): a is Extract<ChatSessionAction, { type: "event" }> => a.type === "event");
    const onEvent = callbacks[0]?.onEvent;
    act(() => {
      for (const text of ["The ", "The bug ", "The bug is ", "The bug is here"]) {
        onEvent!({ type: "message", role: "agent", text, itemId: "i1" });
      }
    });
    expect(events().filter((a) => a.event.type === "agent_message")).toHaveLength(0);
    act(() => frameQueue.splice(0).forEach((callback) => callback(0)));
    expect(events().filter((a) => a.event.type === "agent_message")).toEqual([
      { type: "event", event: { type: "agent_message", text: "The bug is here", itemId: "i1" } },
    ]);
    act(() => onEvent!({ type: "turn_end", stopReason: "end_turn" }));
    expect(events().map((a) => a.event)).toEqual([
      { type: "agent_message", text: "The bug is here", itemId: "i1" },
      { type: "turn_end", stopReason: "end_turn" },
    ]);
    unmount();
  });

  it("commits an inline snapshot transcript with one reducer dispatch", () => {
    const { callbacks, dispatched, unmount } = mountConnection();
    act(() => {
      callbacks[0]?.onSnapshot?.({
        type: "snapshot",
        protocolVersion: 2,
        cursor: 3,
        model: "auto",
        turnState: "idle",
        reset: true,
        transcript: [
          { cursor: 0, event: { type: "message", role: "user", text: "Question", itemId: "u1" } },
          { cursor: 1, event: { type: "message", role: "agent", text: "Answer", itemId: "a1" } },
          { cursor: 2, event: { type: "turn_end", stopReason: "end_turn" } },
        ],
      });
    });
    expect(dispatched).toEqual([
      {
        type: "events",
        events: [
          { type: "session_ready", busy: false, reset: true },
          { type: "user_message", text: "Question", itemId: "u1", messageId: undefined },
          { type: "agent_message", text: "Answer", itemId: "a1", messageId: undefined },
          { type: "turn_end", stopReason: "end_turn" },
          { type: "session_ready", busy: false, reset: false },
        ],
      },
    ]);
    unmount();
  });

  const tailSnapshotEvents = [
    { type: "session_ready" as const, busy: false, reset: true },
    { type: "agent_message" as const, text: "Tail", itemId: "a1", messageId: undefined },
    { type: "session_ready" as const, busy: false, reset: false },
  ];

  function dispatchSnapshot(overrides: Partial<webSessionTransport.SessionSnapshot>) {
      const { callbacks, dispatched, unmount } = mountConnection();
      act(() => {
        callbacks[0]?.onSnapshot?.({
          type: "snapshot",
          protocolVersion: 2,
          cursor: 105,
          model: "auto",
          turnState: "idle",
          reset: true,
          transcript: [{ cursor: 100, event: { type: "message", role: "agent", text: "Tail", itemId: "a1" } }],
          ...overrides,
        });
      });
      unmount();
      return dispatched;
  }

  it("appends tail history bounds in one dispatch and retains them after reset ready", () => {
    const dispatched = dispatchSnapshot({ transcriptFrom: 100, transcriptFloor: 40 });
    expect(dispatched).toEqual([
      { type: "events", events: [...tailSnapshotEvents, { type: "history_bounds", from: 100, floor: 40 }] },
    ]);
    expect(dispatched.reduce(reduceChatSession, initialChatSessionReducerState).view.serverHistory).toEqual({ from: 100, floor: 40 });
  });

  it.each([
    { name: "both bounds", bounds: {} },
    { name: "transcriptFrom", bounds: { transcriptFloor: 40 } },
    { name: "transcriptFloor", bounds: { transcriptFrom: 100 } },
  ])("preserves the legacy event list when $name is absent", ({ bounds }) => {
    expect(dispatchSnapshot(bounds)).toEqual([{ type: "events", events: tailSnapshotEvents }]);
  });

  it("dispatches nothing for bounds without an inline transcript", () => {
    expect(dispatchSnapshot({ transcript: undefined, transcriptFrom: 100, transcriptFloor: 40 })).toEqual([]);
  });

  it("does not reset reducer on reconnect when snapshot reset is false", () => {
    vi.useFakeTimers();
    const { callbacks, dispatched, unmount } = mountConnection();
    const onEvent = callbacks[0]?.onEvent;
    act(() => {
      callbacks[0]?.onReady("auto");
      onEvent?.({ type: "ready", busy: false, reset: false });
      onEvent?.({ type: "message", role: "agent", text: "one", itemId: "i1" });
      onEvent?.({ type: "message", role: "agent", text: "two", itemId: "i2" });
      onEvent?.({ type: "turn_end", stopReason: "end_turn" });
      callbacks[0]?.onClosed();
    });
    act(() => vi.advanceTimersByTime(0));
    const reconnect = callbacks[1]?.onEvent;
    act(() => {
      reconnect?.({ type: "ready", busy: false, reset: false });
      reconnect?.({ type: "message", role: "agent", text: "three", itemId: "i3" });
      reconnect?.({ type: "turn_end", stopReason: "end_turn" });
    });
    expect(
      dispatched.filter((a) => a.type === "event" && a.event.type === "agent_message").map((a) => (a as Extract<ChatSessionAction, { type: "event" }>).event),
    ).toEqual([
      { type: "agent_message", text: "one", itemId: "i1" },
      { type: "agent_message", text: "two", itemId: "i2" },
      { type: "agent_message", text: "three", itemId: "i3" },
    ]);
    expect(dispatched.some((a) => a.type === "reset")).toBe(false);
    unmount();
  });

  it("passes in-memory cursor on in-page reconnect but not on first attach", () => {
    vi.useFakeTimers();
    const resumeCursors: (number | undefined)[] = [];
    const { callbacks } = installConnect((_h, _cb, _p, _m, resumeCursor) => {
      resumeCursors.push(resumeCursor);
    });
    const { unmount } = renderHook(() => useSessionConnection(hookOptions()));
    expect(resumeCursors).toEqual([undefined]);
    act(() => {
      callbacks[0]?.onReady("auto");
      callbacks[0]?.onCursorAdvance?.(4);
      callbacks[0]?.onClosed();
    });
    act(() => vi.advanceTimersByTime(0));
    expect(resumeCursors).toEqual([undefined, 4]);
    unmount();
  });

  it("#1188 keeps a streamed reply that was still buffered when the socket reconnects", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    vi.stubGlobal("requestAnimationFrame", () => 1);
    vi.stubGlobal("cancelAnimationFrame", () => {});
    const resumeCursors: (number | undefined)[] = [];
    const { callbacks, dispatched, unmount } = mountConnection({}, (_h, _cb, _p, _m, resumeCursor) => {
      resumeCursors.push(resumeCursor);
    });
    act(() => {
      callbacks[0]?.onReady("auto");
      callbacks[0]?.onEvent({ type: "message", role: "agent", text: "Final answer", itemId: "i1" });
      callbacks[0]?.onCursorAdvance?.(9);
      callbacks[0]?.onClosed();
    });
    act(() => vi.advanceTimersByTime(0));
    expect(resumeCursors).toEqual([undefined, 9]);
    expect(dispatched.filter((a) => a.type === "event" && a.event.type === "agent_message")).toEqual([
      { type: "event", event: { type: "agent_message", text: "Final answer", itemId: "i1" } },
    ]);
    unmount();
  });

  function renderSnapshotHarness() {
    const { callbacks, dispatched, unmount } = mountConnection();
    const view = () => dispatched.reduce(reduceChatSession, initialChatSessionReducerState).view;
    const snapshot = (overrides: Partial<webSessionTransport.SessionSnapshot>) =>
      act(() => {
        callbacks[0]?.onSnapshot?.({
          type: "snapshot",
          protocolVersion: 2,
          cursor: 0,
          model: "auto",
          turnState: "idle",
          reset: false,
          ...overrides,
        });
      });
    return { snapshot, transcriptError: () => view().transcriptError, promptsBlocked: () => view().promptsBlocked, unmount };
  }

  it("projects transcriptError and promptsBlocked across snapshot updates", () => {
    const h = renderSnapshotHarness();
    const transcript = [{ cursor: 0, event: { type: "message", role: "agent", text: "Answer", itemId: "a1" } }];
    h.snapshot({ transcript: undefined, transcriptError: "forced append failure" });
    expect(h.transcriptError()).toBe("forced append failure");
    h.snapshot({ transcript: undefined });
    expect(h.transcriptError()).toBeUndefined();
    h.snapshot({ reset: true, cursor: 3, transcript, transcriptError: "forced append failure" });
    expect(h.transcriptError()).toBe("forced append failure");
    h.snapshot({ transcript: undefined, transcriptError: "activity report failed" });
    expect(h.transcriptError()).toBe("activity report failed");
    expect(h.promptsBlocked()).toBeUndefined();
    h.snapshot({ transcript: undefined, transcriptError: "forced append failure", promptsBlocked: true });
    expect(h.promptsBlocked()).toBe(true);
    h.snapshot({ reset: true, cursor: 3, transcript, transcriptError: "forced append failure", promptsBlocked: true });
    expect(h.promptsBlocked()).toBe(true);
    h.snapshot({ transcript: undefined });
    expect(h.promptsBlocked()).toBeUndefined();
    h.unmount();
  });

  const unstartableDetail = (status: string) =>
    ({ ...(taskDetail as BrowserTaskDetail), status, session_capable: true, status_explanation: "Worktree missing" }) as BrowserTaskDetail;

  function renderUnstartable(detail: BrowserTaskDetail) {
    const setConnectionState = vi.fn();
    const onSessionInvalidated = vi.fn();
    const { callbacks, dispatched, unmount } = mountConnection({
      detailRef: { current: detail },
      setConnectionState,
      onSessionInvalidated,
    });
    return {
      callbacks,
      setConnectionState,
      onSessionInvalidated,
      noteTexts: () =>
        dispatched
          .reduce(reduceChatSession, initialChatSessionReducerState)
          .view.conversation.flatMap((item) => (item.kind === "note" ? [item.text] : [])),
      unmount,
    };
  }

  function afterOpenFailure(status: string, advanceMs: number, wakeVisible = false) {
      vi.useFakeTimers();
      vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
      const h = renderUnstartable(unstartableDetail(status));
      act(() => {
        h.callbacks[0]?.onEvent({ type: "error", message: webSessionTransport.OPEN_FAILURE });
        h.callbacks[0]?.onClosed();
      });
      act(() => {
        vi.advanceTimersByTime(advanceMs);
        if (wakeVisible) document.dispatchEvent(new Event("visibilitychange"));
      });
      return h;
  }

  it("#1633 stops retrying and shows one can't-start note when the task is in error", () => {
      const h = afterOpenFailure("error", 60_000, true);
      expect(h.callbacks).toHaveLength(1);
      expect(h.setConnectionState).toHaveBeenLastCalledWith("failed");
      expect(h.onSessionInvalidated).toHaveBeenCalledTimes(1);
      expect(h.noteTexts()).toEqual(["Can't start the session: Worktree missing"]);
      h.unmount();
  });

  it("#1633 keeps retrying with backoff when the task is still running", () => {
    const h = afterOpenFailure("running", 500);
    expect(h.callbacks).toHaveLength(2);
    expect(h.setConnectionState).not.toHaveBeenLastCalledWith("failed");
    expect(h.onSessionInvalidated).not.toHaveBeenCalled();
    h.unmount();
  });

  it("#1838 leaves no can't-start note after a transient open failure reconnects", () => {
    vi.useFakeTimers();
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    const h = renderUnstartable(unstartableDetail("running"));
    act(() => {
      h.callbacks[0]?.onReady("auto");
      h.callbacks[0]?.onEvent({ type: "error", message: webSessionTransport.OPEN_FAILURE });
      h.callbacks[0]?.onClosed();
    });
    act(() => vi.advanceTimersByTime(0));
    expect(h.callbacks).toHaveLength(2);
    act(() => h.callbacks[1]?.onReady("auto"));
    expect(h.noteTexts()).toEqual([]);
    h.unmount();
  });

  it("#1838 shows the can't-start note only once a permanent open failure is confirmed", () => {
    vi.useFakeTimers();
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    const h = renderUnstartable(unstartableDetail("error"));
    act(() => h.callbacks[0]?.onEvent({ type: "error", message: webSessionTransport.OPEN_FAILURE }));
    expect(h.noteTexts()).toEqual([]);
    act(() => h.callbacks[0]?.onClosed());
    expect(h.noteTexts()).toEqual(["Can't start the session: Worktree missing"]);
    h.unmount();
  });

  it("#1629 backs off instead of reopening every few milliseconds", () => {
      const { callbacks, unmount } = mountVisibleConnection();
      const opened: number[] = [];
      let elapsed = 0;
      const readyAndCloseNewOpens = () => {
        while (opened.length < callbacks.length) {
          opened.push(elapsed);
          act(() => {
            callbacks[opened.length - 1]?.onReady("auto");
            callbacks[opened.length - 1]?.onClosed();
          });
        }
      };
      readyAndCloseNewOpens();
      while (elapsed < 6000) {
        elapsed += 1;
        act(() => vi.advanceTimersByTime(1));
        readyAndCloseNewOpens();
      }
      expect(opened.length).toBeLessThanOrEqual(5);
      expect(opened.slice(1).map((time, index) => time - opened[index]).slice(1)).toEqual([1000, 2000]);
      unmount();
  });

  it.each([
    ["#1629 reconnects immediately after the stable window", 2, (callbacks: webSessionTransport.WebSessionTransportCallbacks[]) => {
      act(() => callbacks[0]?.onReady("auto"));
      act(() => vi.advanceTimersByTime(5000));
      act(() => callbacks[0]?.onClosed());
    }],
    ["#1629 reconnects immediately after quick cycles then stable connection", 5, (callbacks: webSessionTransport.WebSessionTransportCallbacks[]) => {
      act(() => { callbacks[0]?.onReady("auto"); callbacks[0]?.onClosed(); });
      act(() => vi.advanceTimersByTime(0));
      act(() => { callbacks[1]?.onReady("auto"); callbacks[1]?.onClosed(); });
      act(() => vi.advanceTimersByTime(1000));
      act(() => { callbacks[2]?.onReady("auto"); callbacks[2]?.onClosed(); });
      act(() => vi.advanceTimersByTime(2000));
      act(() => callbacks[3]?.onReady("auto"));
      act(() => vi.advanceTimersByTime(5000));
      act(() => callbacks[3]?.onClosed());
    }],
  ])("%s", (_label, expectedOpens, setup) => {
      const { callbacks, unmount } = mountVisibleConnection();
      setup(callbacks);
      act(() => vi.advanceTimersByTime(0));
      expect(callbacks).toHaveLength(expectedOpens);
      unmount();
  });

  function exhaustStartFailure() {
    vi.useFakeTimers();
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    const onStartFailure = vi.fn();
    const states: SessionConnectionState[] = [];
    const startRetryRef: { current: (() => void) | undefined } = { current: undefined };
    const { callbacks, dispatched, unmount } = mountConnection({
      onStartFailure,
      startRetryRef,
      setConnectionState: (s) => states.push(s),
    });
    const message = "The agent couldn't start: binary missing";
    for (let attempt = 0; attempt < 10 && states[states.length - 1] !== "failed"; attempt++) {
      const latest = callbacks[callbacks.length - 1];
      act(() => {
        latest?.onEvent({ type: "error", message });
        latest?.onClosed();
      });
      expect(dispatched).toEqual([]);
      act(() => vi.advanceTimersByTime(60_000));
    }
    return { callbacks, dispatched, onStartFailure, states, startRetryRef, unmount, message };
  }

  it("remembers a live pre-open error and reports it once after attempts run out", () => {
    const h = exhaustStartFailure();
    expect(h.states).toContain("failed");
    expect(h.onStartFailure).toHaveBeenCalledTimes(1);
    expect(h.onStartFailure).toHaveBeenCalledWith(h.message);
    expect(h.dispatched).toEqual([]);
    h.unmount();
  });

  it("retry opens a new transport and a later success clears the failure", () => {
    const h = exhaustStartFailure();
    const before = h.callbacks.length;
    act(() => h.startRetryRef.current?.());
    expect(h.callbacks).toHaveLength(before + 1);
    expect(h.states[h.states.length - 1]).toBe("connecting");
    act(() => h.callbacks[h.callbacks.length - 1]?.onReady("auto"));
    expect(h.states[h.states.length - 1]).toBe("connected");
    expect(h.onStartFailure).toHaveBeenCalledTimes(1);
    h.unmount();
  });

  it("still dispatches an error that arrives after opening", () => {
    const { callbacks, dispatched, unmount } = mountConnection();
    act(() => {
      callbacks[0]?.onReady("auto");
      callbacks[0]?.onEvent({ type: "error", message: "post-open boom" });
    });
    expect(dispatched).toContainEqual({ type: "event", event: { type: "session_error", message: "post-open boom" } });
    unmount();
  });

  it("still dispatches an error carried in a snapshot", () => {
    const { callbacks, dispatched, unmount } = mountConnection();
    act(() => {
      callbacks[0]?.onSnapshot?.({
        type: "snapshot",
        protocolVersion: 2,
        cursor: 1,
        model: "auto",
        turnState: "idle",
        reset: true,
        transcript: [{ cursor: 0, event: { type: "error", message: "snapshot boom" } }],
      });
    });
    expect(dispatched).toEqual([
      {
        type: "events",
        events: [
          { type: "session_ready", busy: false, reset: true },
          { type: "session_error", message: "snapshot boom" },
          { type: "session_ready", busy: false, reset: false },
        ],
      },
    ]);
    unmount();
  });
});