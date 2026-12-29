import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  createPageStack,
  settleDurationMs,
  type PageOptions,
  type PageStack,
} from "./pageStack";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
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

function underlayWithScrim(): { el: HTMLElement; scrim: HTMLElement } {
  const el = document.createElement("div");
  const scrim = document.createElement("div");
  scrim.className = "page-stack-below-scrim";
  el.appendChild(scrim);
  document.body.appendChild(el);
  return { el, scrim };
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

describe("settleDurationMs", () => {
  it("clamps fast settles and defaults slow ones", () => {
    expect(settleDurationMs(0, 1)).toBe(0);
    expect(settleDurationMs(-5, 1)).toBe(0);
    expect(settleDurationMs(100, 1)).toBe(100);
    expect(settleDurationMs(10, 1)).toBe(80);
    expect(settleDurationMs(500, 1)).toBe(220);
    expect(settleDurationMs(100, 0.45)).toBe(220);
    expect(settleDurationMs(100, 0.4)).toBe(220);
  });
});

describe("pageStack swipes", () => {
  it("a left swipe reveals the forward destination while dragging and calls onForward once", () => {
    const { stack, page, onForward } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 152, 1005));
    expect(stack.getSnapshot().reveal).toEqual({ hash: "#/t/a/diff", direction: "forward" });
    page.dispatchEvent(touch("touchmove", 100, 1010));
    page.dispatchEvent(touch("touchend", 100, 1010));
    transitionEnd(page);
    expect(onForward).toHaveBeenCalledTimes(1);
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBe("slid");
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("a right swipe reveals the back destination and calls onBack once", () => {
    const { stack, page, onBack } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    expect(stack.getSnapshot().reveal).toEqual({ hash: "#/", direction: "back" });
    page.dispatchEvent(touch("touchmove", 300, 1010));
    page.dispatchEvent(touch("touchend", 300, 1010));
    transitionEnd(page);
    expect(onBack).toHaveBeenCalledTimes(1);
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBe("slid");
  });

  it("crossing back over the origin never changes direction or the reveal", () => {
    const { stack, page, onBack, onForward } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    expect(stack.getSnapshot().reveal).toEqual({ hash: "#/", direction: "back" });
    page.dispatchEvent(touch("touchmove", 300, 1010));
    page.dispatchEvent(touch("touchmove", 180, 1020));
    flushFrames();
    expect(stack.getSnapshot().reveal).toEqual({ hash: "#/", direction: "back" });
    page.dispatchEvent(touch("touchend", 180, 2000));
    transitionEnd(page);
    expect(onBack).not.toHaveBeenCalled();
    expect(onForward).not.toHaveBeenCalled();
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("a second attached and detached page does not break back() or the next swipe on the first", () => {
    const first = setup();
    const secondPage = makePage();
    const detachSecond = first.stack.attachPage(secondPage, () => ({
      onBack: vi.fn(),
      onForward: vi.fn(),
    }));
    swipeRight(first.page);
    transitionEnd(first.page);
    first.stack.routeShown();
    detachSecond();
    first.stack.back(first.page);
    transitionEnd(first.page);
    expect(first.onBack).toHaveBeenCalledTimes(2);
    first.stack.routeShown();
    swipeLeft(first.page, 2000);
    transitionEnd(first.page);
    expect(first.onForward).toHaveBeenCalledTimes(1);
    first.stack.routeShown();
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("detach mid commit settle calls onBack once and routeShown then gives entrance slid", () => {
    const { stack, page, onBack, detach } = setup();
    stack.back(page);
    detach();
    expect(onBack).toHaveBeenCalledTimes(1);
    expect(gestureBusyGate.isBusy()).toBe(true);
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBe("slid");
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("detach after an unrelated hash change does not navigate", () => {
    const { stack, page, onBack, detach } = setup();
    stack.back(page);
    location.hash = "#/t/b";
    detach();
    expect(onBack).not.toHaveBeenCalled();
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("busy gate is held through land and balanced after commit, cancel, second finger, touchcancel, detach and cap", () => {
    const commit = setup();
    swipeRight(commit.page);
    transitionEnd(commit.page);
    expect(gestureBusyGate.isBusy()).toBe(true);
    commit.stack.routeShown();
    expect(gestureBusyGate.isBusy()).toBe(false);

    const cancel = setup();
    cancel.page.dispatchEvent(touch("touchstart", 200, 1000));
    cancel.page.dispatchEvent(touch("touchmove", 248, 1010));
    cancel.page.dispatchEvent(touch("touchmove", 260, 2000));
    cancel.page.dispatchEvent(touch("touchend", 260, 2000));
    transitionEnd(cancel.page);
    expect(gestureBusyGate.isBusy()).toBe(false);

    const second = setup();
    second.page.dispatchEvent(touch("touchstart", 200, 1000));
    second.page.dispatchEvent(touch("touchmove", 248, 1010));
    second.page.dispatchEvent(touch("touchstart", 200, 1020, 2));
    expect(gestureBusyGate.isBusy()).toBe(false);

    const cancelled = setup();
    cancelled.page.dispatchEvent(touch("touchstart", 200, 1000));
    cancelled.page.dispatchEvent(touch("touchmove", 248, 1010));
    cancelled.page.dispatchEvent(touch("touchcancel", 248, 1020));
    expect(gestureBusyGate.isBusy()).toBe(false);

    const detached = setup();
    detached.stack.back(detached.page);
    detached.detach();
    expect(gestureBusyGate.isBusy()).toBe(true);
    detached.stack.routeShown();
    expect(gestureBusyGate.isBusy()).toBe(false);

    const capped = setup();
    capped.stack.back(capped.page);
    vi.advanceTimersByTime(1300);
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("no snapshot change on touchend when already revealed", () => {
    const { stack, page } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 152, 1005));
    const before = stack.getSnapshot();
    page.dispatchEvent(touch("touchmove", 100, 1010));
    page.dispatchEvent(touch("touchend", 100, 1010));
    expect(stack.getSnapshot()).toBe(before);
  });

  it("live destination is not revealed by a drag or a cancelled drag, and revealed within 60ms of a commit when requestAnimationFrame never fires", () => {
    const onBack = vi.fn();
    const stack = createPageStack();
    stack.setDestinations((direction) => (direction === "back" ? "#/t/a" : "#/t/b"));
    const page = makePage();
    stack.attachPage(page, () => ({ onBack, onForward: vi.fn() }));
    location.hash = "#/t/a/diff";
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    page.dispatchEvent(touch("touchmove", 300, 1010));
    flushFrames();
    expect(stack.getSnapshot().reveal).toBeNull();
    page.dispatchEvent(touch("touchend", 300, 2000));
    transitionEnd(page);
    expect(stack.getSnapshot().reveal).toBeNull();

    vi.stubGlobal("requestAnimationFrame", () => 1);
    vi.stubGlobal("cancelAnimationFrame", () => undefined);
    page.dispatchEvent(touch("touchstart", 200, 3000));
    page.dispatchEvent(touch("touchmove", 248, 3005));
    page.dispatchEvent(touch("touchmove", 300, 3010));
    page.dispatchEvent(touch("touchend", 300, 3010));
    expect(stack.getSnapshot().reveal).toBeNull();
    vi.advanceTimersByTime(60);
    expect(stack.getSnapshot().reveal).toEqual({ hash: "#/t/a", direction: "back" });
    transitionEnd(page);
    expect(onBack).toHaveBeenCalledTimes(1);
    stack.routeShown();
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("bubbled transitionend from a child is ignored", () => {
    const { page, onBack } = setup();
    const child = document.createElement("span");
    page.appendChild(child);
    swipeRight(page);
    const event = new Event("transitionend", { bubbles: true });
    Object.defineProperty(event, "propertyName", { value: "transform" });
    child.dispatchEvent(event);
    expect(onBack).not.toHaveBeenCalled();
    expect(gestureBusyGate.isBusy()).toBe(true);
    transitionEnd(page);
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("callback is read at commit time", () => {
    const firstBack = vi.fn();
    const secondBack = vi.fn();
    let current = firstBack;
    const stack = createPageStack();
    stack.setDestinations((direction) => (direction === "back" ? "#/" : "#/t/a/diff"));
    const page = makePage();
    stack.attachPage(page, () => ({ onBack: () => current(), onForward: vi.fn() }));
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    current = secondBack;
    page.dispatchEvent(touch("touchmove", 300, 1010));
    page.dispatchEvent(touch("touchend", 300, 1010));
    transitionEnd(page);
    expect(firstBack).not.toHaveBeenCalled();
    expect(secondBack).toHaveBeenCalledTimes(1);
  });

  it("back() twice navigates once", () => {
    const { stack, page, onBack } = setup();
    stack.back(page);
    stack.back(page);
    transitionEnd(page);
    expect(onBack).toHaveBeenCalledTimes(1);
    stack.routeShown();
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("-117px underlay start on back() and 0 at the end", () => {

    const { stack, page } = setup();
    const { el } = underlayWithScrim();
    let atFlush = "";
    el.getBoundingClientRect = (): DOMRect => {
      atFlush = el.style.transform;
      return new DOMRect(0, 0, 390, 10);
    };
    stack.back(page);
    stack.setUnderlay(el);
    expect(atFlush).toBe("translate3d(-117px, 0px, 0px)");
    expect(el.style.transform).toBe("translate3d(0px, 0px, 0px)");
    transitionEnd(page);
    expect(el.style.transform).toBe("translate3d(0px, 0px, 0px)");
  });
  it("a two-finger touchmove during a committed settle does not cancel the navigation", () => {
    const { stack, page, onBack } = setup();
    swipeRight(page);
    page.dispatchEvent(touch("touchmove", 300, 1020, 2));
    transitionEnd(page);
    expect(onBack).toHaveBeenCalledTimes(1);
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBe("slid");
  });

  it("scrim opacity at mid drag", () => {
    const { stack, page } = setup();
    const { el, scrim } = underlayWithScrim();
    stack.setUnderlay(el);
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    page.dispatchEvent(touch("touchmove", 295, 1010));
    flushFrames();
    expect(el.style.transform).toBe("translate3d(-102.9px, 0px, 0px)");
    expect(Number(scrim.style.opacity)).toBeCloseTo(0.1 * (1 - 47 / 390), 6);
    page.dispatchEvent(touch("touchcancel", 295, 1020));
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("late underlay joins with the remaining time", () => {
    const { stack, page } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    page.dispatchEvent(touch("touchmove", 260, 2000));
    page.dispatchEvent(touch("touchend", 260, 2000));
    const { el } = underlayWithScrim();
    stack.setUnderlay(el);
    expect(el.style.transform).toBe("translate3d(-117px, 0px, 0px)");
    expect(el.style.transition).toBe("transform 220ms var(--ease-spring)");
    transitionEnd(page);
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("setUnderlay(null) clears styles", () => {
    const { stack, page } = setup();
    const { el, scrim } = underlayWithScrim();
    stack.setUnderlay(el);
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    page.dispatchEvent(touch("touchmove", 300, 1010));
    flushFrames();
    stack.setUnderlay(null);
    expect(el.style.transform).toBe("");
    expect(el.style.transition).toBe("");
    expect(el.style.willChange).toBe("");
    expect(scrim.style.opacity).toBe("");
    expect(scrim.style.transition).toBe("");
    page.dispatchEvent(touch("touchcancel", 300, 1020));
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("cap returns to rest", () => {
    const { stack, page } = setup();
    stack.back(page);
    vi.advanceTimersByTime(1300);
    expect(stack.getSnapshot()).toEqual({ entrance: null, pushing: false, reveal: null });
    expect(page.style.transform).toBe("");
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("next swipe works after each exit", () => {
    const { stack, page, onBack, onForward } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1010));
    page.dispatchEvent(touch("touchmove", 260, 2000));
    page.dispatchEvent(touch("touchend", 260, 2000));
    transitionEnd(page);
    swipeLeft(page, 3000);
    transitionEnd(page);
    expect(onForward).toHaveBeenCalledTimes(1);
    stack.routeShown();
    stack.back(page);
    vi.advanceTimersByTime(1300);
    expect(stack.getSnapshot().entrance).toBe("slid");
    swipeRight(page, 4000);
    transitionEnd(page);
    expect(onBack).toHaveBeenCalledTimes(2);
    stack.routeShown();
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("push then routeShown keeps push, pushEnded clears pushing, a later unrelated routeShown gives null", () => {
    const { stack } = setup();
    stack.push("#/t/a/diff");
    expect(location.hash).toBe("#/t/a/diff");
    expect(stack.getSnapshot()).toEqual({ entrance: "push", pushing: true, reveal: null });
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBe("push");
    stack.pushEnded();
    expect(stack.getSnapshot()).toEqual({ entrance: "push", pushing: false, reveal: null });
    location.hash = "#/settings";
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBeNull();
  });

  it("an interrupted push does not swallow a later landing on the pushed hash", () => {
    const onForward = vi.fn();
    const stack = createPageStack();
    stack.setDestinations((direction) => (direction === "back" ? "#/" : "#/t/b"));
    const page = makePage();
    stack.attachPage(page, () => ({ onBack: vi.fn(), onForward }));
    stack.push("#/t/b");
    expect(location.hash).toBe("#/t/b");
    location.hash = "#/";
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBeNull();
    swipeLeft(page);
    transitionEnd(page);
    expect(onForward).toHaveBeenCalledTimes(1);
    location.hash = "#/t/b";
    stack.routeShown();
    expect(stack.getSnapshot().entrance).toBe("slid");
    expect(gestureBusyGate.isBusy()).toBe(false);
  });

  it("list hash blocks back", () => {
    const { stack, page, onBack } = setup();
    location.hash = "#/";
    stack.back(page);
    expect(onBack).not.toHaveBeenCalled();
    expect(gestureBusyGate.isBusy()).toBe(false);
    location.hash = "#/p/x";
    stack.back(page);
    expect(onBack).not.toHaveBeenCalled();
  });

  it("no transform is written synchronously in touchmove", () => {
    const { page } = setup();
    page.dispatchEvent(touch("touchstart", 200, 1000));
    page.dispatchEvent(touch("touchmove", 248, 1005));
    page.dispatchEvent(touch("touchmove", 300, 1010));
    expect(page.style.transform).toBe("");
    flushFrames();
    expect(page.style.transform).toBe("translate3d(52px, 0px, 0px)");
    page.dispatchEvent(touch("touchcancel", 300, 1020));
    expect(gestureBusyGate.isBusy()).toBe(false);
  });
});
