import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useEarlierHistory } from "./useEarlierHistory";

const PREPEND_DISPATCH = {
  type: "event" as const,
  event: {
    type: "prepend" as const,
    events: [
      { type: "user_message" as const, text: "Older", itemId: "old", messageId: undefined },
      { type: "session_error" as const, message: "Old restore failure" },
    ],
    from: 10,
  },
};

function page(from = 10) {
  return {
    protocolVersion: 2, from, floor: 0,
    events: [
      { cursor: from, payload: { type: "message", role: "user", text: "Older", itemId: "old" } },
      { cursor: from + 1, payload: { type: "artifact", kind: "file", title: "Old artifact" } },
      { cursor: from + 2, payload: { type: "error", message: "Old restore failure" } },
    ].map((event) => ({ type: "event", protocolVersion: 2, ...event })),
  };
}

const response = (body = page()) => new Response(JSON.stringify(body));
function deferredFetch() {
  let resolve!: (value: Response) => void;
  const fetchImpl = vi.fn<typeof fetch>().mockImplementation(() => new Promise<Response>((done) => { resolve = done; }));
  return { fetchImpl, resolve: (value = response()) => resolve(value) };
}

function setup(fetchImpl: typeof fetch, hasEarlierLocally = false) {
  const dispatch = vi.fn();
  const revealEarlier = vi.fn(() => 12);
  const hook = renderHook((props) => useEarlierHistory({
    ...props, dispatch, revealEarlier, fetchImpl,
  }), {
    initialProps: {
      handle: "repo/task",
      serverHistory: { from: 100, floor: 0 } as { from: number; floor: number } | undefined,
      hasEarlierLocally,
    },
  });
  return { ...hook, dispatch, revealEarlier };
}

describe("useEarlierHistory", () => {
  it("fetches, guards, retries, discards stale pages, and dispatches prepends", async () => {
    const fetchImpl = vi.fn<typeof fetch>().mockResolvedValue(response());
    const { result, dispatch } = setup(fetchImpl);
    expect(result.current.hasEarlier).toBe(true);
    act(() => expect(result.current.loadEarlier()).toBe(0));
    expect(fetchImpl).toHaveBeenCalledExactlyOnceWith(
      "/api/tasks/repo%2Ftask/session/transcript?before=100",
      { method: "GET", signal: expect.any(AbortSignal) },
    );
    await waitFor(() => expect(dispatch).toHaveBeenCalledExactlyOnceWith(PREPEND_DISPATCH));
    expect(result.current.error).toBe(false);

    const pending = deferredFetch();
    const guarded = setup(pending.fetchImpl);
    act(() => { for (let i = 0; i < 3; i += 1) expect(guarded.result.current.loadEarlier()).toBe(0); });
    expect(pending.fetchImpl).toHaveBeenCalledOnce();
    await act(async () => pending.resolve());
    expect(guarded.dispatch).toHaveBeenCalledOnce();

    const retryFetch = vi.fn<typeof fetch>().mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(response());
    const retry = setup(retryFetch);
    act(() => expect(retry.result.current.loadEarlier()).toBe(0));
    await waitFor(() => expect(retry.result.current.error).toBe(true));
    expect(retry.result.current.hasEarlier).toBe(true);
    expect(retry.dispatch).not.toHaveBeenCalled();
    act(() => expect(retry.result.current.loadEarlier()).toBe(0));
    expect(retry.result.current.error).toBe(false);
    await waitFor(() => expect(retry.dispatch).toHaveBeenCalledOnce());
    expect(retryFetch).toHaveBeenCalledTimes(2);

    for (const from of [100, 101]) {
      const staleFetch = vi.fn<typeof fetch>().mockResolvedValue(response({ ...page(from), events: [] }));
      const stale = setup(staleFetch);
      await act(async () => expect(stale.result.current.loadEarlier()).toBe(0));
      expect(staleFetch).toHaveBeenCalledOnce();
      expect(stale.dispatch).not.toHaveBeenCalled();
      expect(stale.result.current.error).toBe(false);
      expect(stale.result.current.hasEarlier).toBe(true);
    }

    const boundPending = deferredFetch();
    const bound = setup(boundPending.fetchImpl);
    act(() => bound.result.current.loadEarlier());
    bound.rerender({ handle: "repo/task", serverHistory: { from: 5, floor: 0 }, hasEarlierLocally: false });
    await act(async () => boundPending.resolve());
    expect(bound.dispatch).not.toHaveBeenCalled();

    for (const serverHistory of [{ from: 200, floor: 20 }, { from: 200, floor: 0 }, { from: 100, floor: 20 }]) {
      const late = deferredFetch();
      const lateHook = setup(late.fetchImpl);
      act(() => lateHook.result.current.loadEarlier());
      lateHook.rerender({ handle: "repo/task", serverHistory, hasEarlierLocally: false });
      await act(async () => late.resolve());
      expect(lateHook.dispatch).not.toHaveBeenCalled();
      expect(lateHook.result.current.error).toBe(false);
      act(() => lateHook.result.current.loadEarlier());
      expect(late.fetchImpl).toHaveBeenCalledTimes(2);
      expect(late.fetchImpl).toHaveBeenLastCalledWith(
        `/api/tasks/repo%2Ftask/session/transcript?before=${serverHistory.from}`,
        { method: "GET", signal: expect.any(AbortSignal) },
      );
      await act(async () => late.resolve(response(page(50))));
      expect(lateHook.dispatch).toHaveBeenCalledOnce();
      expect(lateHook.result.current.error).toBe(false);
    }

    const same = deferredFetch();
    const sameHook = setup(same.fetchImpl);
    act(() => sameHook.result.current.loadEarlier());
    sameHook.rerender({ handle: "repo/task", serverHistory: { from: 100, floor: 0 }, hasEarlierLocally: false });
    await act(async () => same.resolve());
    expect(sameHook.dispatch).toHaveBeenCalledExactlyOnceWith(PREPEND_DISPATCH);
    expect(sameHook.result.current.error).toBe(false);
  });

  it("aborts in-flight work and keeps local reveal synchronous", async () => {
    const pending = deferredFetch();
    const { result, dispatch, unmount } = setup(pending.fetchImpl);
    act(() => result.current.loadEarlier());
    const signal = pending.fetchImpl.mock.calls[0]![1]!.signal!;
    expect(signal.aborted).toBe(false);
    unmount();
    expect(signal.aborted).toBe(true);
    await act(async () => pending.resolve());
    expect(dispatch).not.toHaveBeenCalled();

    const oldRequest = deferredFetch();
    const newRequest = deferredFetch();
    const fetchImpl = vi.fn<typeof fetch>()
      .mockImplementationOnce(oldRequest.fetchImpl)
      .mockImplementationOnce(newRequest.fetchImpl);
    const handleChange = setup(fetchImpl);
    act(() => handleChange.result.current.loadEarlier());
    handleChange.rerender({ handle: "repo/other", serverHistory: { from: 100, floor: 0 }, hasEarlierLocally: false });
    expect(fetchImpl.mock.calls[0]![1]!.signal!.aborted).toBe(true);
    act(() => handleChange.result.current.loadEarlier());
    expect(fetchImpl).toHaveBeenCalledTimes(2);
    expect(fetchImpl.mock.calls[1]![0]).toContain("repo%2Fother");
    await act(async () => oldRequest.resolve());
    expect(handleChange.dispatch).not.toHaveBeenCalled();
    act(() => handleChange.result.current.loadEarlier());
    expect(fetchImpl).toHaveBeenCalledTimes(2);
    await act(async () => newRequest.resolve());
    expect(handleChange.dispatch).toHaveBeenCalledOnce();
    expect(handleChange.result.current.error).toBe(false);

    const localFetch = vi.fn<typeof fetch>();
    const local = setup(localFetch, true);
    expect(local.result.current.hasEarlier).toBe(true);
    act(() => expect(local.result.current.loadEarlier()).toBe(12));
    expect(local.revealEarlier).toHaveBeenCalledOnce();
    expect(localFetch).not.toHaveBeenCalled();
    expect(local.dispatch).not.toHaveBeenCalled();

    const exhaustedFetch = vi.fn<typeof fetch>();
    const exhausted = setup(exhaustedFetch);
    exhausted.rerender({ handle: "repo/task", serverHistory: { from: 3, floor: 3 }, hasEarlierLocally: false });
    expect(exhausted.result.current.hasEarlier).toBe(false);
    act(() => expect(exhausted.result.current.loadEarlier()).toBe(0));
    exhausted.rerender({ handle: "repo/task", serverHistory: undefined, hasEarlierLocally: false });
    expect(exhausted.result.current.hasEarlier).toBe(false);
    act(() => expect(exhausted.result.current.loadEarlier()).toBe(0));
    expect(exhaustedFetch).not.toHaveBeenCalled();
  });
});