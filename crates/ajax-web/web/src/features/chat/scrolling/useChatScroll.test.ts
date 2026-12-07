import { describe, it, expect, vi, afterEach, type UIEvent } from "vitest";
import { renderHook, act } from "@testing-library/react";
import * as sessionViewport from "@/shared/lib/sessionViewport";
import {
  useChatScroll,
  PIN_THRESHOLD_PX,
  resetReadingPositionsForTests,
} from "./useChatScroll";
import { stubScrollMetrics } from "./transcriptLayout.testHelpers";
import { transcriptAtLiveEdge, transcriptScrollBottom } from "@/shared/lib/sessionViewport";
import { AUTO_LOAD_COOLDOWN_MS } from "./historyScroll";

describe("useChatScroll", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    resetReadingPositionsForTests();
  });

  function mountScroll(
    sessionKey = "s1",
    revision = 0,
    initialHistoryScroll?: {
      hasEarlier: boolean;
      revealEarlier: () => number;
      windowGeneration: number;
    },
    initialMetrics?: [number, number, number],
  ) {
    const thread = document.createElement("div");
    thread.className = "session-thread";
    const inner = document.createElement("div");
    inner.className = "session-thread-inner";
    inner.appendChild(document.createElement("article"));
    thread.appendChild(inner);
    stubScrollMetrics(thread, ...(initialMetrics ?? [1200, 400, 0]));
    const threadRef = { current: thread };
    const layoutTransitionRef = { current: false };
    const view = renderHook(
      ({ rev, key, historyScroll }) =>
        useChatScroll({ threadRef, revision: rev, sessionKey: key, layoutTransitionRef, historyScroll }),
      { initialProps: { rev: revision, key: sessionKey, historyScroll: initialHistoryScroll } },
    );
    return { view, thread, threadRef, layoutTransitionRef };
  }

  function scrollEvent(view: ReturnType<typeof mountScroll>["view"], thread: HTMLDivElement, top: number) {
    thread.scrollTop = top;
    act(() => view.result.current.onThreadScroll({ currentTarget: thread } as UIEvent<HTMLDivElement>));
  }

  function historyScrollHarness(revealEarlier = vi.fn(() => 1)) {
    let windowGeneration = 0;
    return {
      revealEarlier,
      get historyScroll() {
        return {
          hasEarlier: true,
          revealEarlier: () => {
            windowGeneration += 1;
            return revealEarlier();
          },
          get windowGeneration() {
            return windowGeneration;
          },
        };
      },
      windowGeneration: () => windowGeneration,
    };
  }

  function installResizeObserver(topRef: { current: number }) {
    const resizeCallbacks: Array<() => void> = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: () => void) {
          resizeCallbacks.push(callback);
        }
        observe() {}
        disconnect() {}
      },
    );
    vi.spyOn(HTMLDivElement.prototype, "getBoundingClientRect").mockImplementation(
      () => ({ top: topRef.current }) as DOMRect,
    );
    return () => act(() => resizeCallbacks[resizeCallbacks.length - 1]());
  }

  function bareThread(scrollHeight = 1200, clientHeight = 400, scrollTop = 0) {
    const thread = document.createElement("div");
    thread.className = "session-thread";
    stubScrollMetrics(thread, scrollHeight, clientHeight, scrollTop);
    return { thread, threadRef: { current: thread } };
  }

  function remountChat(threadRef: { current: HTMLDivElement }, sessionKey: string) {
    return renderHook(
      ({ sessionKey: key }) => useChatScroll({ threadRef, revision: 0, sessionKey: key }),
      { initialProps: { sessionKey } },
    );
  }

  it("samples pin from scroll with 16px slop from the live edge", () => {
    const { thread, view } = mountScroll();
    expect(thread.scrollTop).toBe(0);
    expect(transcriptAtLiveEdge(thread, PIN_THRESHOLD_PX)).toBe(true);
    stubScrollMetrics(thread, 1200, 400, 0);
    scrollEvent(view, thread, -20);
    expect(view.result.current.behind).toBe(true);
    scrollEvent(view, thread, -10);
    expect(view.result.current.behind).toBe(false);
  });

  it("re-pins on session identity change", () => {
    const { thread, view } = mountScroll("s1");
    scrollEvent(view, thread, -80);
    act(() => view.rerender({ rev: 0, key: "s2", historyScroll: undefined }));
    expect(thread.scrollTop).toBe(0);
    expect(view.result.current.behind).toBe(false);
  });

  it("does not move scrollTop when unpinned and revision grows", () => {
    const { thread, view } = mountScroll("s1", 0);
    stubScrollMetrics(thread, 1200, 400, -120);
    scrollEvent(view, thread, -120);
    Object.defineProperty(thread, "scrollHeight", { configurable: true, value: 1400 });
    act(() => view.rerender({ rev: 1, key: "s1", historyScroll: undefined }));
    expect(thread.scrollTop).toBe(-120);
  });

  it("keeps the reading position when content lands at the live edge while unpinned (#1716)", async () => {
    const { thread, view } = mountScroll("s1", 0);
    stubScrollMetrics(thread, 1200, 400, -120);
    scrollEvent(view, thread, -120);
    Object.defineProperty(thread, "scrollHeight", { configurable: true, value: 1278 });
    await act(async () => {
      thread.firstElementChild!.appendChild(document.createElement("article"));
    });
    expect(thread.scrollTop).toBe(-198);
  });

  it("keeps the reading position when the head resizes above the thread (#1636 #1716)", () => {
    const topRef = { current: 0 };
    const fireResize = installResizeObserver(topRef);
    const { thread, view } = mountScroll("s1", 0);
    stubScrollMetrics(thread, 1200, 400, -120);
    scrollEvent(view, thread, -120);
    topRef.current = 26;
    Object.defineProperty(thread, "clientHeight", { configurable: true, value: 374 });
    fireResize();
    expect(thread.scrollTop).toBe(-120);
    Object.defineProperty(thread, "clientHeight", { configurable: true, value: 400 });
    fireResize();
    expect(thread.scrollTop).toBe(-94);
    topRef.current = 0;
    fireResize();
    expect(thread.scrollTop).toBe(-120);
  });

  function prependRestore(sh: number, newSh: number, scrollTop: number) {
    let windowGeneration = 0;
    const { view, thread } = mountScroll("s1", 0, {
      hasEarlier: true,
      revealEarlier: () => {
        windowGeneration += 1;
        Object.defineProperty(thread, "scrollHeight", { configurable: true, value: newSh });
        return 2;
      },
      windowGeneration: 0,
    });
    stubScrollMetrics(thread, sh, 400, scrollTop);
    return { view, thread, generation: () => windowGeneration };
  }

  it("restores scroll position after prepend-style history reveal", () => {
    const { view, thread, generation } = prependRestore(1200, 1500, -180);
    scrollEvent(view, thread, -180);
    act(() => view.result.current.loadEarlier());
    act(() => view.rerender({ rev: 0, key: "s1", historyScroll: { hasEarlier: true, revealEarlier: () => 0, windowGeneration: generation() } }));
    expect(thread.scrollTop).toBe(-180);
    expect(view.result.current.behind).toBe(true);
  });

  it("restores scroll position after prepend even when the window fits the viewport", () => {
    const { view, thread, generation } = prependRestore(300, 500, 0);
    expect(transcriptAtLiveEdge(thread, PIN_THRESHOLD_PX)).toBe(true);
    expect(view.result.current.behind).toBe(false);
    act(() => view.result.current.loadEarlier());
    act(() => view.rerender({ rev: 0, key: "s1", historyScroll: { hasEarlier: true, revealEarlier: () => 0, windowGeneration: generation() } }));
    expect(thread.scrollTop).toBe(0);
    expect(view.result.current.behind).toBe(false);
  });

  it("does not pin to live edge while a prepend restore is pending", () => {
    const pinSpy = vi.spyOn(sessionViewport, "pinTranscriptToLiveEdge");
    const { view, thread } = mountScroll("s1", 0, {
      hasEarlier: true,
      revealEarlier: () => 2,
      windowGeneration: 0,
    });
    stubScrollMetrics(thread, 1200, 400, 0);
    pinSpy.mockClear();
    act(() => view.result.current.loadEarlier());
    act(() => thread.querySelector("article")!.appendChild(document.createElement("span")));
    expect(pinSpy).not.toHaveBeenCalled();
    pinSpy.mockRestore();
  });

  it.each([
    ["armed after scroll then cooldown", true],
    ["first approach without prior arming pass", false],
  ])("auto-loads earlier rows near the history edge (%s)", async (_label, scrollFirst) => {
    vi.useFakeTimers();
    vi.setSystemTime(0);
    const { revealEarlier, historyScroll } = historyScrollHarness();
    const { view, thread } = mountScroll("s1", 0, historyScroll);
    if (scrollFirst) {
      stubScrollMetrics(thread, 1200, 400, -400);
      scrollEvent(view, thread, -400);
    }
    stubScrollMetrics(thread, 1200, 400, -750);
    if (!scrollFirst) scrollEvent(view, thread, -750);
    expect(revealEarlier).not.toHaveBeenCalled();
    act(() => {
      vi.setSystemTime(AUTO_LOAD_COOLDOWN_MS + 10);
      view.result.current.onThreadScroll({ currentTarget: thread } as UIEvent<HTMLDivElement>);
    });
    expect(revealEarlier).toHaveBeenCalledOnce();
    vi.useRealTimers();
  });

  it("fills the viewport while the tail does not overflow and earlier history remains", () => {
    const { revealEarlier, historyScroll, windowGeneration } = historyScrollHarness(vi.fn(() => 2));
    const { view, thread } = mountScroll("s1", 0, historyScroll, [300, 400, 0]);
    expect(revealEarlier).toHaveBeenCalledOnce();
    Object.defineProperty(thread, "scrollHeight", { configurable: true, value: 500 });
    act(() =>
      view.rerender({
        rev: 0,
        key: "s1",
        historyScroll: { hasEarlier: true, revealEarlier: () => 2, windowGeneration: windowGeneration() },
      }),
    );
    expect(revealEarlier).toHaveBeenCalledOnce();
    expect(thread.scrollTop).toBe(0);
  });

  it("restores the reading position after Chat → Diff → Back for the same session (#1629)", () => {
    const rafQueue: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      rafQueue.push(cb);
      return rafQueue.length;
    });
    const { thread, threadRef } = bareThread();
    const first = remountChat(threadRef, "s1");
    stubScrollMetrics(thread, 1200, 400, -120);
    scrollEvent(first, thread, -120);
    expect(first.result.current.behind).toBe(true);
    first.unmount();
    stubScrollMetrics(thread, 1400, 400, -120);
    const second = remountChat(threadRef, "s1");
    act(() => {
      while (rafQueue.length) rafQueue.shift()?.(0);
    });
    expect(
      Math.abs(transcriptScrollBottom(thread.scrollTop, thread.scrollHeight, thread.clientHeight) - 120),
    ).toBeLessThanOrEqual(4);
    expect(second.result.current.behind).toBe(true);
    second.unmount();
  });

  it.each([
    ["pinned at unmount stays at live edge", "s1", [-120, 0], 0, false],
    ["different session starts at live edge", "s2", [-120], 0, false],
  ])("#1629 %s", (_label, remountKey, scrollTops, expectedTop, expectedBehind) => {
    const { thread, threadRef } = bareThread();
    const first = remountChat(threadRef, "s1");
    for (const top of scrollTops) {
      stubScrollMetrics(thread, 1200, 400, top);
      scrollEvent(first, thread, top);
    }
    first.unmount();
    stubScrollMetrics(thread, 1200, 400, scrollTops[0] ?? -120);
    const second = remountChat(threadRef, remountKey);
    expect(thread.scrollTop).toBe(expectedTop);
    expect(second.result.current.behind).toBe(expectedBehind);
    second.unmount();
  });
});