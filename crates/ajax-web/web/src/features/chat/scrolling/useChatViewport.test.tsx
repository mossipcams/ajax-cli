import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { useChatViewport } from "./useChatViewport";
import {
  expectThreadAtLiveEdge,
  installTranscriptScrollIntoViewMock,
  mockScrollByToAdjustScrollTop,
  stubScrollMetrics,
  syncTranscriptLayoutRects,
} from "./transcriptLayout.testHelpers";

const keyboardState = vi.hoisted(() => ({
  keyboardOpen: false,
  keyboardHeight: 0,
  innerHeight: 800,
  visualViewportHeight: 800,
}));

vi.mock("@/shared/hooks/useMobileKeyboard", () => ({
  useMobileKeyboard: () => ({
    isMobile: true,
    keyboardOpen: keyboardState.keyboardOpen,
    keyboardHeight: keyboardState.keyboardHeight,
    innerHeight: keyboardState.innerHeight,
    visualViewportHeight: keyboardState.visualViewportHeight,
  }),
}));

describe("useChatViewport", () => {
  const rafQueue: FrameRequestCallback[] = [];
  let restoreScrollIntoView: (() => void) | undefined;
  let restoreScrollBy: (() => void) | undefined;

  beforeEach(() => {
    keyboardState.keyboardOpen = false;
    keyboardState.keyboardHeight = 0;
    keyboardState.innerHeight = 800;
    keyboardState.visualViewportHeight = 800;
    document.documentElement.removeAttribute("data-session-viewport");
    rafQueue.length = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      rafQueue.push(cb);
      return rafQueue.length;
    });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    restoreScrollIntoView = installTranscriptScrollIntoViewMock();
    restoreScrollBy = mockScrollByToAdjustScrollTop();
  });

  afterEach(() => {
    document.documentElement.removeAttribute("data-session-viewport");
    restoreScrollIntoView?.();
    restoreScrollBy?.();
    vi.unstubAllGlobals();
  });

  function flushLayoutSettle(max = 8) {
    act(() => {
      for (let i = 0; i < max && rafQueue.length; i++) {
        rafQueue.shift()?.(0);
      }
    });
  }

  function setKeyboard(open: boolean, height = open ? 300 : 0, vvh = open ? 500 : 800) {
    keyboardState.keyboardOpen = open;
    keyboardState.keyboardHeight = height;
    keyboardState.visualViewportHeight = vvh;
  }

  function mountHook(pinned = true, extras: Partial<Parameters<typeof useChatViewport>[0]> = {}) {
    const thread = document.createElement("div");
    thread.className = "session-thread";
    const inner = document.createElement("div");
    inner.className = "session-thread-inner";
    const row = document.createElement("article");
    inner.appendChild(row);
    thread.appendChild(inner);
    stubScrollMetrics(thread, 1200, 400, pinned ? 0 : -120);
    const composer = document.createElement("textarea");
    Object.defineProperty(composer, "offsetHeight", { configurable: true, value: 44 });
    const threadRef = { current: thread };
    const composerRef = { current: composer };
    const pinnedRef = { current: pinned };
    const ignoreScrollIntentRef = { current: false };
    const layoutTransitionRef = { current: false };
    const view = renderHook(() =>
      useChatViewport({ threadRef, composerRef, pinnedRef, ignoreScrollIntentRef, layoutTransitionRef, ...extras }),
    );
    return { view, thread, inner, row, composer, pinnedRef, ignoreScrollIntentRef, layoutTransitionRef };
  }

  function rerenderKeyboard(view: ReturnType<typeof mountHook>["view"]) {
    view.rerender();
    flushLayoutSettle();
  }

  function sampleScroll(thread: HTMLDivElement, top: number) {
    thread.scrollTop = top;
    syncTranscriptLayoutRects(thread);
    thread.dispatchEvent(new Event("scroll"));
  }

  it("restores and holds the live bottom while a pinned keyboard band closes", () => {
    const { view, thread } = mountHook(true);
    expect(document.documentElement.getAttribute("data-session-viewport")).toBe("owned");
    expect(view.result.current.surfaceStyle).toBeUndefined();
    setKeyboard(true);
    view.rerender();
    Object.defineProperty(thread, "clientHeight", { configurable: true, value: 250 });
    Object.defineProperty(thread, "scrollHeight", { configurable: true, value: 1200 });
    thread.scrollTop = 0;
    syncTranscriptLayoutRects(thread);
    stubScrollMetrics(thread, 1200, 400, -400);
    thread.dispatchEvent(new Event("scroll"));
    setKeyboard(false);
    view.rerender();
    act(() => {
      Object.defineProperty(thread, "clientHeight", { configurable: true, value: 320 });
      rafQueue.shift()?.(0);
      expectThreadAtLiveEdge(thread);
    });
    act(() => {
      Object.defineProperty(thread, "clientHeight", { configurable: true, value: 400 });
      syncTranscriptLayoutRects(thread);
      rafQueue.shift()?.(0);
      expectThreadAtLiveEdge(thread);
    });
    flushLayoutSettle(4);
    expectThreadAtLiveEdge(thread);
  });

  it.each([
    ["preserves scrollTop when reading history across keyboard close", -120, -60, -120],
    ["ignores Safari resize-generated scroll during keyboard transition", -200, -567, -200],
  ])("%s", (_label, initialTop, midTop, expected) => {
    const { view, thread } = mountHook(false);
    stubScrollMetrics(thread, 1200, 400, initialTop);
    thread.dispatchEvent(new Event("scroll"));
    setKeyboard(true);
    view.rerender();
    sampleScroll(thread, midTop);
    flushLayoutSettle();
    setKeyboard(false);
    rerenderKeyboard(view);
    expect(thread.scrollTop).toBe(expected);
  });

  it("does not adjust scrollTop during settle when reading history", () => {
    const { view, thread } = mountHook(false);
    stubScrollMetrics(thread, 1200, 400, -120);
    thread.dispatchEvent(new Event("scroll"));
    setKeyboard(true);
    rerenderKeyboard(view);
    setKeyboard(false);
    view.rerender();
    Object.defineProperty(thread, "clientHeight", { configurable: true, value: 500 });
    thread.scrollTop = -60;
    syncTranscriptLayoutRects(thread);
    act(() => {
      rafQueue.shift()?.(0);
      expect(thread.scrollTop).toBe(-60);
    });
    flushLayoutSettle(4);
    expect(thread.scrollTop).toBe(-120);
  });

  it.each([
    ["#1705: preserves user-gesture scroll position when keyboard closes", (thread: HTMLDivElement) => {
      thread.dispatchEvent(new Event("touchstart", { bubbles: true }));
      sampleScroll(thread, -400);
      thread.dispatchEvent(new Event("touchend", { bubbles: true }));
    }, -400],
    ["#1705: preserves scroll after iOS touch sequence with pointercancel", (thread: HTMLDivElement) => {
      thread.dispatchEvent(new Event("touchstart", { bubbles: true }));
      thread.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerType: "touch", isPrimary: true }));
      thread.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, pointerType: "touch", isPrimary: true }));
      sampleScroll(thread, -350);
      thread.dispatchEvent(new Event("touchend", { bubbles: true }));
    }, -350],
    ["#1705: preserves momentum scroll position after touchend when keyboard closes", (thread: HTMLDivElement) => {
      thread.dispatchEvent(new Event("touchstart", { bubbles: true }));
      sampleScroll(thread, -300);
      thread.dispatchEvent(new Event("touchend", { bubbles: true }));
      sampleScroll(thread, -450);
    }, -450],
  ] as const)("%s", (_label, gesture, expected) => {
    const { view, thread } = mountHook(false);
    stubScrollMetrics(thread, 1200, 400, -200);
    thread.dispatchEvent(new Event("scroll"));
    setKeyboard(true);
    rerenderKeyboard(view);
    gesture(thread);
    flushLayoutSettle();
    setKeyboard(false);
    rerenderKeyboard(view);
    expect(thread.scrollTop).toBe(expected);
  });

  it.each([
    [
      "post-momentum scroll is not user-driven while keyboard is open",
      true,
      (thread: HTMLDivElement) => {
        thread.dispatchEvent(new Event("touchstart", { bubbles: true }));
        sampleScroll(thread, -400);
        thread.dispatchEvent(new Event("touchend", { bubbles: true }));
        vi.setSystemTime(Date.now() + 350);
        sampleScroll(thread, -567);
      },
      undefined,
    ],
    [
      "ignoreScrollIntentRef blocks pre-keyboard geometry capture",
      false,
      (thread: HTMLDivElement, ignore?: { current: boolean }) => {
        thread.dispatchEvent(new Event("touchstart", { bubbles: true }));
        sampleScroll(thread, -400);
        thread.dispatchEvent(new Event("touchend", { bubbles: true }));
        if (ignore) {
          ignore.current = true;
          sampleScroll(thread, -567);
          ignore.current = false;
        }
      },
      undefined,
    ],
    [
      "pointerup on window clears non-touch gesture",
      true,
      (thread: HTMLDivElement) => {
        thread.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerType: "mouse", isPrimary: true }));
        sampleScroll(thread, -400);
        window.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, pointerType: "mouse", isPrimary: true }));
        vi.setSystemTime(Date.now() + 350);
        sampleScroll(thread, -567);
      },
      undefined,
    ],
  ] as const)("%s", (_label, fakeDate, gesture, _extra) => {
    if (fakeDate) vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const { view, thread, ignoreScrollIntentRef } = mountHook(false);
      stubScrollMetrics(thread, 1200, 400, -200);
      thread.dispatchEvent(new Event("scroll"));
      setKeyboard(true);
      rerenderKeyboard(view);
      gesture(thread, ignoreScrollIntentRef);
      setKeyboard(false);
      rerenderKeyboard(view);
      expect(thread.scrollTop).toBe(-400);
    } finally {
      if (fakeDate) vi.useRealTimers();
    }
  });

  it("restores pre-keyboard scroll when pinnedRef drifts true during keyboard (#930)", () => {
    const { view, thread, pinnedRef } = mountHook(false);
    stubScrollMetrics(thread, 13108, 400, -6585);
    thread.dispatchEvent(new Event("scroll"));
    setKeyboard(true);
    view.rerender();
    pinnedRef.current = true;
    flushLayoutSettle();
    setKeyboard(false);
    rerenderKeyboard(view);
    expect(thread.scrollTop).toBe(-6585);
  });

  it("applies surface paddingBottom on iOS Safari keyboard band", () => {
    const { view } = mountHook();
    setKeyboard(true);
    keyboardState.innerHeight = 800;
    view.rerender();
    expect(view.result.current.surfaceStyle).toEqual({ paddingBottom: 300 });
  });

  it("calls onRestoreLiveEdge after keyboard close restores live bottom", () => {
    const onRestoreLiveEdge = vi.fn();
    const { view } = mountHook(true, { onRestoreLiveEdge });
    setKeyboard(true);
    rerenderKeyboard(view);
    setKeyboard(false);
    rerenderKeyboard(view);
    expect(onRestoreLiveEdge).toHaveBeenCalledOnce();
    view.unmount();
  });
});