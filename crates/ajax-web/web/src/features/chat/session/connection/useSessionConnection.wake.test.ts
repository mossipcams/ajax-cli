import { renderHook, act } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as webSessionTransport from "../transport/public";
import {
  MAX_HANDSHAKE_ATTEMPTS,
  RECONNECT_BASE_MS,
  RECONNECT_MAX_MS,
} from "../../sessionChatSeed";
import { initialConnectionState } from "./connectionState";
import { OPEN_TIMEOUT_MS, WAKE_REOPEN_MS, useSessionConnection } from "./useSessionConnection";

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

function renderConnection(
  overrides: Partial<Parameters<typeof useSessionConnection>[0]> = {},
) {
  const transport: webSessionTransport.WebSessionTransport = {
    sendPrompt: vi.fn(() => "prompt-1"),
    sendCancel: vi.fn(),
    setModel: vi.fn(),
    setConfigOption: vi.fn(),
    respondPermission: vi.fn(),
    dispose: vi.fn(),
  };
  const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
  vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation(
    (_handle, nextCallbacks) => {
      callbacks.push(nextCallbacks);
      return transport;
    },
  );
  const setConnectionState = vi.fn();
  const { unmount } = renderHook(() =>
    useSessionConnection(hookOptions({ setConnectionState, ...overrides })),
  );
  return { callbacks, transport, setConnectionState, unmount };
}

function setHidden(hidden: boolean) {
  vi.spyOn(document, "visibilityState", "get").mockReturnValue(hidden ? "hidden" : "visible");
}

describe("useSessionConnection open timeout and wake reopen", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it("opens a second transport and disposes the first when an open times out", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, transport, unmount } = renderConnection();

    act(() => vi.advanceTimersByTime(OPEN_TIMEOUT_MS));
    expect(transport.dispose).toHaveBeenCalled();

    act(() => vi.advanceTimersByTime(RECONNECT_BASE_MS));
    expect(callbacks).toHaveLength(2);
    unmount();
  });

  it("does not time out before OPEN_TIMEOUT_MS", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, unmount } = renderConnection();

    act(() => vi.advanceTimersByTime(OPEN_TIMEOUT_MS - 1));

    expect(callbacks).toHaveLength(1);
    unmount();
  });

  it("clears the open timeout when ready fires", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, unmount } = renderConnection();

    act(() => callbacks[0]?.onReady("auto"));
    act(() => vi.advanceTimersByTime(60_000));

    expect(callbacks).toHaveLength(1);
    unmount();
  });

  it("clears the open timeout when agent pending fires", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, unmount } = renderConnection();

    act(() => callbacks[0]?.onAgentPending?.());
    act(() => vi.advanceTimersByTime(60_000));

    expect(callbacks).toHaveLength(1);
    unmount();
  });

  it("keeps the connection open when the socket opens but the snapshot is slower than OPEN_TIMEOUT_MS (#1791)", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, transport, setConnectionState, unmount } = renderConnection();

    act(() => callbacks[0]?.onOpen?.());
    act(() => vi.advanceTimersByTime(OPEN_TIMEOUT_MS * 2));

    act(() =>
      callbacks[0]?.onSnapshot?.({
        type: "snapshot",
        protocolVersion: 2,
        cursor: 0,
        model: "auto",
        turnState: "idle",
        reset: false,
      })
    );
    act(() => callbacks[0]?.onReady("auto"));

    expect(transport.dispose).not.toHaveBeenCalled();
    expect(callbacks).toHaveLength(1);
    expect(setConnectionState).toHaveBeenLastCalledWith("connected");
    unmount();
  });

  it("counts timed-out opens as failed handshakes and stops reopening", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, setConnectionState, unmount } = renderConnection();

    for (let attempt = 0; attempt < MAX_HANDSHAKE_ATTEMPTS; attempt += 1) {
      act(() => vi.advanceTimersByTime(OPEN_TIMEOUT_MS));
      act(() => vi.advanceTimersByTime(RECONNECT_MAX_MS));
    }
    act(() => vi.advanceTimersByTime(OPEN_TIMEOUT_MS));

    expect(callbacks).toHaveLength(MAX_HANDSHAKE_ATTEMPTS + 1);
    act(() => vi.advanceTimersByTime(60_000));
    expect(callbacks).toHaveLength(MAX_HANDSHAKE_ATTEMPTS + 1);
    expect(setConnectionState).toHaveBeenLastCalledWith("failed");
    unmount();
  });

  it("reopens immediately when the page returns visible after a long hidden period", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, unmount } = renderConnection();

    act(() => callbacks[0]?.onReady("auto"));
    setHidden(true);
    act(() => document.dispatchEvent(new Event("visibilitychange")));
    act(() => vi.advanceTimersByTime(WAKE_REOPEN_MS));
    setHidden(false);
    act(() => document.dispatchEvent(new Event("visibilitychange")));

    expect(callbacks).toHaveLength(2);
    unmount();
  });

  it("does not reopen when the hidden period is shorter than WAKE_REOPEN_MS", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, unmount } = renderConnection();

    act(() => callbacks[0]?.onReady("auto"));
    setHidden(true);
    act(() => document.dispatchEvent(new Event("visibilitychange")));
    act(() => vi.advanceTimersByTime(WAKE_REOPEN_MS - 1));
    setHidden(false);
    act(() => document.dispatchEvent(new Event("visibilitychange")));

    expect(callbacks).toHaveLength(1);
    unmount();
  });

  it("does not reopen on a visibilitychange to visible without a preceding hidden period", () => {
    vi.useFakeTimers();
    setHidden(false);
    const { callbacks, unmount } = renderConnection();

    act(() => callbacks[0]?.onReady("auto"));
    act(() => document.dispatchEvent(new Event("visibilitychange")));

    expect(callbacks).toHaveLength(1);
    unmount();
  });
});