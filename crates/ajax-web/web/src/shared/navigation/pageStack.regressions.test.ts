import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  createPageStack,
  type PageOptions,
  type PageStack,
} from "./pageStack";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
import { setTerminalDoubleTapPending, setTerminalSelecting } from "@/shared/lib/terminalSelecting";
import { captureSwipe, markNavigationStart } from "@/shared/lib/telemetry";

vi.mock("@/shared/lib/telemetry", async (original) => ({
  ...(await original<typeof import("@/shared/lib/telemetry")>()),
  captureSwipe: vi.fn(),
  markNavigationStart: vi.fn(),
}));

type Frame = { id: number; cb: FrameRequestCallback };
let frames: Frame[] = [];
let nextFrameId = 1;

function flushFrames(): void {
  while (frames.length > 0) {
    const pending = frames;
    frames = [];
    for (const frame of pending) frame.cb(0);
  }
}

function touch(type: string, x: number, t: number, fingers = 1, target?: HTMLElement): Event {
  const event = new Event(type, { bubbles: true, cancelable: true });
  const points = Array.from({ length: fingers }, () => ({ clientX: x, clientY: 200 }));
  Object.defineProperty(event, "touches", { value: points });
  Object.defineProperty(event, "changedTouches", { value: points });
  Object.defineProperty(event, "timeStamp", { value: t });
  if (target) Object.defineProperty(event, "target", { value: target });
  return event;
}

function transitionEnd(page: HTMLElement): void {
  const event = new Event("transitionend", { bubbles: true });
  Object.defineProperty(event, "propertyName", { value: "transform" });
  page.dispatchEvent(event);
}

function makePage(): HTMLElement {
  const page = document.createElement("div");
  Object.defineProperty(page, "clientWidth", { value: 390, configurable: true });
  document.body.appendChild(page);
  return page;
}

interface Setup {
  stack: PageStack;
  page: HTMLElement;
  onBack: ReturnType<typeof vi.fn>;
  onForward: ReturnType<typeof vi.fn>;
  detach: () => void;
}

function setup(options: Partial<PageOptions> = {}): Setup {
  const onBack = vi.fn();
  const onForward = vi.fn();
  const stack = createPageStack();
  stack.setDestinations((direction) => (direction === "back" ? "#/" : "#/t/a/diff"));
  const page = makePage();
  const detach = stack.attachPage(page, () => ({ onBack, onForward, ...options }));
  return { stack, page, onBack, onForward, detach };
}

function swipeRight(page: HTMLElement, endT = 1010): void {
  page.dispatchEvent(touch("touchstart", 200, endT - 10));
  page.dispatchEvent(touch("touchmove", 248, endT - 5));
  page.dispatchEvent(touch("touchmove", 300, endT));
  page.dispatchEvent(touch("touchend", 300, endT));
}

function swipeLeft(page: HTMLElement, endT = 1010): void {
  page.dispatchEvent(touch("touchstart", 200, endT - 10));
  page.dispatchEvent(touch("touchmove", 152, endT - 5));
  page.dispatchEvent(touch("touchmove", 100, endT));
  page.dispatchEvent(touch("touchend", 100, endT));
}

beforeEach(() => {
  vi.useFakeTimers();
  frames = [];
  nextFrameId = 1;
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    const id = nextFrameId++;
    frames.push({ id, cb });
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => {
    frames = frames.filter((frame) => frame.id !== id);
  });
  location.hash = "#/t/a";
});

afterEach(() => {
  vi.advanceTimersByTime(3000);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("pageStack regressions", () => {
  beforeEach(() => {
    vi.mocked(captureSwipe).mockClear();
    vi.mocked(markNavigationStart).mockClear();
  });

  afterEach(() => {
    setTerminalSelecting(false);
    setTerminalDoubleTapPending(false);
  });

  it("#1077 frees the page after a landing that never shows and accepts the next swipe", () => {
    const { stack, page, onForward } = setup();
    swipeLeft(page);
    transitionEnd(page);
    expect(onForward).toHaveBeenCalledTimes(1);
    expect(gestureBusyGate.isBusy()).toBe(true);
    vi.advanceTimersByTime(1000);
    expect(gestureBusyGate.isBusy()).toBe(false);
    expect(page.style.transform).toBe("");
    swipeLeft(page, 2000);
    transitionEnd(page);
    expect(onForward).toHaveBeenCalledTimes(2);
    stack.routeShown();
  });

  it("aborts when terminal selecting starts mid swipe", () => {
    const { page, onForward } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    setTerminalSelecting(true);
    page.dispatchEvent(touch("touchmove", 152, 1005));
    page.dispatchEvent(touch("touchmove", 100, 1010));
    page.dispatchEvent(touch("touchend", 100, 1010));
    expect(onForward).not.toHaveBeenCalled();
    expect(page.style.transform).toBe("");
  });

  it("does not arm on a terminal while a double tap is pending", () => {
    const { page, onForward } = setup();
    const child = document.createElement("div");
    child.className = "terminal-host";
    page.appendChild(child);
    setTerminalDoubleTapPending(true);
    child.dispatchEvent(touch("touchstart", 200, 1000));
    child.dispatchEvent(touch("touchmove", 152, 1005));
    child.dispatchEvent(touch("touchmove", 100, 1010));
    child.dispatchEvent(touch("touchend", 100, 1010));
    expect(onForward).not.toHaveBeenCalled();
    expect(page.style.transform).toBe("");
    setTerminalDoubleTapPending(false);
    swipeLeft(page, 2000);
    transitionEnd(page);
    expect(onForward).toHaveBeenCalledTimes(1);
  });

  it.each(["session-tool-output", "session-diff-body", "md-block", "md-table-wrap"])("leaves touch scrolling to %s bodies (#1153)", (className) => {
    const { page, onForward } = setup();
    const child = document.createElement("div");
    child.className = className;
    page.appendChild(child);
    child.dispatchEvent(touch("touchstart", 200, 1000));
    const move = touch("touchmove", 152, 1005);
    child.dispatchEvent(move);
    expect(move.defaultPrevented).toBe(false);
    child.dispatchEvent(touch("touchmove", 100, 1010));
    child.dispatchEvent(touch("touchend", 100, 1010));
    expect(onForward).not.toHaveBeenCalled();
    expect(page.style.transform).toBe("");
  });

  it("measures the edge zone from the page's left edge", () => {
    const { page } = setup();
    page.getBoundingClientRect = (): DOMRect => new DOMRect(100, 0, 390, 10);
    page.dispatchEvent(touch("touchstart", 120, 1000));
    page.dispatchEvent(touch("touchmove", 130, 1005));
    page.dispatchEvent(touch("touchmove", 140, 1010));
    flushFrames();
    expect(page.style.transform).toBe("translate3d(10px, 0px, 0px)");
    page.dispatchEvent(touch("touchcancel", 140, 1020));
    page.dispatchEvent(touch("touchstart", 200, 2000));
    page.dispatchEvent(touch("touchmove", 210, 2005));
    page.dispatchEvent(touch("touchmove", 220, 2010));
    flushFrames();
    expect(page.style.transform).toBe("");
  });

  it.each(["a textarea target", "a 300ms hold"])("needs the full 48px on %s", (kind) => {
    const { page } = setup();
    const target = document.createElement("textarea");
    page.appendChild(target);
    const dispatchTarget = kind === "a textarea target" ? target : page;
    dispatchTarget.dispatchEvent(touch("touchstart", 40, 1000));
    dispatchTarget.dispatchEvent(touch("touchmove", 80, kind === "a textarea target" ? 1005 : 1300));
    expect(page.getAttribute("data-page-motion")).toBeNull();
    dispatchTarget.dispatchEvent(touch("touchmove", 90, kind === "a textarea target" ? 1010 : 1310));
    expect(page.getAttribute("data-page-motion")).toBe("back");
    dispatchTarget.dispatchEvent(touch("touchcancel", 90, 1320));
  });

  it("#1657 a cancelled swipe leaves no inline transform, transition or data-page-motion", () => {
    const { page, onForward } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 152, 1005));
    page.dispatchEvent(touch("touchmove", 160, 1010));
    page.dispatchEvent(touch("touchend", 160, 2000));
    transitionEnd(page);
    expect(onForward).not.toHaveBeenCalled();
    expect(page.style.transform).toBe("");
    expect(page.style.transition).toBe("");
    expect(page.getAttribute("data-page-motion")).toBeNull();
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("a second finger cancels the swipe", () => {
    const { page, onForward } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 152, 1005));
    page.dispatchEvent(touch("touchstart", 200, 1020, 2));
    page.dispatchEvent(touch("touchend", 200, 1025));
    expect(onForward).not.toHaveBeenCalled();
    expect(page.style.transform).toBe("");
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("reports a committed and a cancelled swipe once each and nothing for an unarmed drag", () => {
    const { stack, page } = setup();
    swipeLeft(page);
    transitionEnd(page);
    expect(captureSwipe).toHaveBeenCalledTimes(1);
    expect(captureSwipe).toHaveBeenCalledWith(
      expect.objectContaining({ direction: "left", completed: true, cancelled: false, page_width_px: 390, settle_ms: expect.any(Number), distance_px: expect.any(Number) }),
    );
    stack.routeShown();
    page.dispatchEvent(touch("touchstart", 200, 2000));
    page.dispatchEvent(touch("touchmove", 152, 2005));
    page.dispatchEvent(touch("touchmove", 160, 2010));
    page.dispatchEvent(touch("touchend", 160, 3000));
    transitionEnd(page);
    expect(captureSwipe).toHaveBeenCalledTimes(2);
    expect(captureSwipe).toHaveBeenLastCalledWith(
      expect.objectContaining({ direction: "left", completed: false, cancelled: true, page_width_px: 390, settle_ms: expect.any(Number), distance_px: expect.any(Number) }),
    );
    page.dispatchEvent(touch("touchstart", 200, 4000));
    page.dispatchEvent(touch("touchmove", 220, 4005));
    page.dispatchEvent(touch("touchend", 220, 4010));
    expect(captureSwipe).toHaveBeenCalledTimes(2);
  });

  it("#1763 keeps the moved page off screen until the route is shown", () => {
    const { stack, page } = setup();
    swipeRight(page);
    transitionEnd(page);
    expect(page.style.transform).toMatch(/^translate3d\(390px, 0(px)?, 0(px)?\)$/);
    expect(gestureBusyGate.isBusy()).toBe(true);
    vi.advanceTimersByTime(500);
    expect(page.style.transform).toMatch(/^translate3d\(390px, 0(px)?, 0(px)?\)$/);
    expect(gestureBusyGate.isBusy()).toBe(true);
    stack.routeShown();
    expect(page.style.transform).toBe("");
    expect(gestureBusyGate.isBusy()).toBe(false);
  });
  it("ignores touch events without touch points", () => {
    const { page, onForward } = setup();
    const errors: unknown[] = [];
    const onError = (event: Event): void => {
      errors.push(event);
      event.preventDefault();
    };
    window.addEventListener("error", onError);
    try {
      page.dispatchEvent(touch("touchstart", 200, 1000, 0));
      page.dispatchEvent(touch("touchmove", 200, 1005, 0));
      expect(errors).toEqual([]);
      page.dispatchEvent(touch("touchstart", 200, 2000));
      page.dispatchEvent(touch("touchmove", 152, 2005));
      page.dispatchEvent(touch("touchmove", 100, 2008, 0));
      page.dispatchEvent(touch("touchmove", 100, 2010));
      page.dispatchEvent(touch("touchend", 100, 2010));
      transitionEnd(page);
      expect(onForward).toHaveBeenCalledTimes(1);
      expect(errors).toEqual([]);
    } finally {
      window.removeEventListener("error", onError);
    }
  });
});
