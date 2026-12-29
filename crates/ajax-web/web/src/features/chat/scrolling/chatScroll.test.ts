import { describe, expect, it, vi } from "vitest";
import { createChatScroll, HISTORY_COOLDOWN_MS } from "./chatScroll";
import { makeFake, makeRowAt, mutationDisconnected, relayout, resizeDisconnected } from "./chatScroll.testHelpers";

describe("chatScroll", () => {
  it("pinned stays pinned on growth, resize and keyboard", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    expect(cs.atLatest()).toBe(true);
    makeRowAt(fake, "r5", 5, 100);
    fake.fireMutation();
    expect(fake.state.scrollTop).toBe(0);
    fake.state.clientHeight = 320;
    relayout(fake);
    fake.fireResize();
    expect(fake.state.scrollTop).toBe(0);
    cs.setKeyboardOpen(true);
    cs.setKeyboardOpen(false);
    expect(fake.state.scrollTop).toBe(0);
    expect(cs.atLatest()).toBe(true);
  });

  it("16px slop", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-16);
    expect(cs.atLatest()).toBe(true);
    fake.scrollTo(-17);
    expect(cs.atLatest()).toBe(false);
  });

  it("leave and return with new rows appended restores the same row at the same offset (#1629 #1708)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detach = cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    const before = fake.rect("r1").top;
    detach();
    makeRowAt(fake, "r5", 5, 100);
    makeRowAt(fake, "r6", 6, 100);
    fake.thread.scrollTop = 0;
    cs.attach(fake.thread, fake.inner, "k");
    expect(fake.rect("r1").top).toBe(before);
    expect(cs.atLatest()).toBe(false);
  });

  it("returning before the row has rendered, then it renders", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detach = cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    const before = fake.rect("r1").top;
    detach();
    fake.row("r1").remove();
    fake.heights.clear();
    for (const row of fake.rows()) {
      fake.heights.set(row, 100);
    }
    fake.thread.scrollTop = 0;
    cs.attach(fake.thread, fake.inner, "k");
    expect(cs.atLatest()).toBe(true);
    makeRowAt(fake, "r1", 1, 100);
    fake.fireMutation();
    expect(fake.rect("r1").top).toBe(before);
    expect(cs.atLatest()).toBe(false);
  });

  it("the reader scrolling cancels a pending return", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detach = cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    detach();
    fake.row("r1").remove();
    fake.heights.clear();
    for (const row of fake.rows()) {
      fake.heights.set(row, 100);
    }
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-50);
    const before = fake.rect("r2").top;
    makeRowAt(fake, "r1", 1, 100);
    fake.fireMutation();
    expect(fake.rect("r2").top).toBe(before);
    expect(fake.rect("r1").top).not.toBe(0);
    expect(cs.atLatest()).toBe(false);
  });

  it("leaving from the latest returns to the latest", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detach = cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    fake.scrollTo(0);
    detach();
    makeRowAt(fake, "r5", 5, 100);
    cs.attach(fake.thread, fake.inner, "k");
    expect(cs.atLatest()).toBe(true);
    expect(fake.state.scrollTop).toBe(0);
  });

  it("two keys do not share a place", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detachA = cs.attach(fake.thread, fake.inner, "a");
    fake.scrollTo(-100);
    const aTop = fake.rect("r1").top;
    detachA();
    const detachB = cs.attach(fake.thread, fake.inner, "b");
    fake.scrollTo(-50);
    detachB();
    fake.thread.scrollTop = 0;
    cs.attach(fake.thread, fake.inner, "a");
    expect(fake.rect("r1").top).toBe(aTop);
  });

  it("detach when hidden keeps the saved place", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detach = cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    const before = fake.rect("r1").top;
    fake.state.clientHeight = 0;
    relayout(fake);
    detach();
    fake.state.clientHeight = 300;
    relayout(fake);
    cs.attach(fake.thread, fake.inner, "k");
    expect(fake.rect("r1").top).toBe(before);
  });

  it("keyboard opens and closes while reading ends at the same scrollTop (#930)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    const beforeTop = fake.rect("r1").top;
    const beforeScrollTop = fake.state.scrollTop;
    fake.state.clientHeight = 150;
    relayout(fake);
    cs.setKeyboardOpen(true);
    fake.fireResize();
    expect(fake.rect("r1").top).toBe(beforeTop);
    fake.state.clientHeight = 300;
    relayout(fake);
    cs.setKeyboardOpen(false);
    fake.fireResize();
    expect(fake.rect("r1").top).toBe(beforeTop);
    expect(fake.state.scrollTop).toBe(beforeScrollTop);
  });

  it("Safari scroll without a gesture while the keyboard is open is undone (#930)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    cs.setKeyboardOpen(true);
    fake.scrollTo(-50);
    expect(fake.state.scrollTop).toBe(-100);
    expect(fake.rect("r1").top).toBe(0);
  });

  it("touch scroll is kept (#1705)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    fake.thread.dispatchEvent(new Event("touchstart"));
    fake.scrollTo(-130);
    fake.thread.dispatchEvent(new Event("touchend"));
    expect(fake.state.scrollTop).toBe(-130);
  });

  it("momentum after touchend is kept (#1705)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    fake.thread.dispatchEvent(new Event("touchstart"));
    fake.scrollTo(-120);
    fake.thread.dispatchEvent(new Event("touchend"));
    vi.advanceTimersByTime(100);
    fake.scrollTo(-140);
    expect(fake.state.scrollTop).toBe(-140);
  });

  it("a touch sequence with pointercancel while the keyboard is open is kept (#1705)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    cs.setKeyboardOpen(true);
    for (const [target, type] of [[fake.thread, "pointerdown"], [window, "pointercancel"]] as const) {
      const event = new Event(type) as Event & { pointerType?: string; isPrimary?: boolean };
      event.pointerType = "touch";
      event.isPrimary = true;
      target.dispatchEvent(event);
    }
    fake.thread.dispatchEvent(new Event("touchstart"));
    fake.scrollTo(-130);
    fake.thread.dispatchEvent(new Event("touchend"));
    expect(fake.state.scrollTop).toBe(-130);
  });

  it("scroll 350ms after the gesture ended is undone", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    cs.setKeyboardOpen(true);
    fake.thread.dispatchEvent(new Event("touchstart"));
    fake.scrollTo(-130);
    fake.thread.dispatchEvent(new Event("touchend"));
    vi.advanceTimersByTime(350);
    fake.scrollTo(-100);
    expect(fake.state.scrollTop).toBe(-130);
  });

  it("autoload arming, 200px band and cooldown", () => {
    const fake = makeFake(10, 100);
    const cs = createChatScroll();
    const load = vi.fn();
    cs.setHistory({ hasEarlier: true, loadEarlier: load, generation: 1 });
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    expect(load).not.toHaveBeenCalled();
    fake.scrollTo(-700);
    expect(load).toHaveBeenCalledTimes(1);
    fake.scrollTo(-100);
    fake.scrollTo(-700);
    expect(load).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(HISTORY_COOLDOWN_MS);
    fake.scrollTo(-100);
    fake.scrollTo(-700);
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("fill once per generation", () => {
    const fake = makeFake(2, 100);
    const cs = createChatScroll();
    const load = vi.fn();
    cs.setHistory({ hasEarlier: true, loadEarlier: load, generation: 1 });
    cs.attach(fake.thread, fake.inner, "k");
    cs.settle();
    expect(load).toHaveBeenCalledTimes(1);
    cs.settle();
    expect(load).toHaveBeenCalledTimes(1);
    cs.setHistory({ hasEarlier: true, loadEarlier: load, generation: 2 });
    cs.settle();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("history revealed above keeps the text in place", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const load = vi.fn();
    cs.setHistory({ hasEarlier: true, loadEarlier: load, generation: 1 });
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    const before = fake.rect("r1").top;
    makeRowAt(fake, "old", 0, 100);
    fake.fireMutation();
    expect(fake.rect("r1").top).toBe(before);
  });

  it("toLatest returns to the latest", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    cs.toLatest();
    expect(fake.state.scrollTop).toBe(0);
    expect(cs.atLatest()).toBe(true);
  });

  it("listeners run once per change", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const listener = vi.fn();
    cs.subscribe(listener);
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    expect(listener).toHaveBeenCalledTimes(1);
    fake.scrollTo(-120);
    expect(listener).toHaveBeenCalledTimes(1);
    fake.scrollTo(0);
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it("no callbacks after detach", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detach = cs.attach(fake.thread, fake.inner, "k");
    detach();
    expect(mutationDisconnected).toBe(1);
    expect(resizeDisconnected).toBe(2);
    fake.scrollTo(-100);
    fake.fireMutation();
    expect(fake.state.scrollTop).toBe(-100);
  });

  it("attach with a new key after reading notifies listeners and is at the latest", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const listener = vi.fn();
    cs.subscribe(listener);
    const detach = cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    expect(listener).toHaveBeenCalledTimes(1);
    detach();
    cs.attach(fake.thread, fake.inner, "new");
    expect(listener).toHaveBeenCalledTimes(2);
    expect(cs.atLatest()).toBe(true);
  });

  it("returning after rows are added below and above restores the row at the same offset from the thread top (#1708)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    const detach = cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    const before = fake.rect("r1").top;
    detach();
    makeRowAt(fake, "r5", 5, 100);
    makeRowAt(fake, "r6", 6, 100);
    makeRowAt(fake, "r7", 7, 100);
    makeRowAt(fake, "new1", 0, 100);
    makeRowAt(fake, "new2", 0, 100);
    cs.attach(fake.thread, fake.inner, "k");
    expect(fake.rect("r1").top).toBe(before);
    expect(fake.rect("r1").top - fake.thread.getBoundingClientRect().top).toBe(before - 0);
    expect(cs.atLatest()).toBe(false);
  });

  it("starting to scroll up while output arrives is not pulled back", () => {
    for (const trigger of ["mutation", "resize"] as const) {
      const fake = makeFake();
      const cs = createChatScroll();
      cs.attach(fake.thread, fake.inner, "k");
      fake.thread.dispatchEvent(new Event("touchstart"));
      fake.thread.scrollTop = -60;
      makeRowAt(fake, "r5", 5, 200);
      if (trigger === "mutation") {
        fake.fireMutation();
      } else {
        fake.fireResize();
      }
      expect(fake.state.scrollTop).not.toBe(0);
      expect(cs.atLatest()).toBe(false);
      const before = fake.rect("r1").top;
      fake.thread.dispatchEvent(new Event("scroll"));
      makeRowAt(fake, "r6", 6, 200);
      fake.fireMutation();
      expect(fake.rect("r1").top).toBe(before);
    }
  });

  it("a small move inside the live edge is not fought during the gesture and is pinned after it", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.thread.dispatchEvent(new Event("touchstart"));
    fake.thread.scrollTop = -10;
    fake.fireMutation();
    expect(fake.state.scrollTop).toBe(-10);
    expect(cs.atLatest()).toBe(true);
    fake.thread.dispatchEvent(new Event("touchend"));
    for (let i = 0; i < 3; i += 1) {
      vi.advanceTimersByTime(100);
      fake.fireMutation();
    }
    vi.advanceTimersByTime(50);
    fake.fireMutation();
    expect(fake.state.scrollTop).toBe(0);
  });

  it("movement without a gesture at the latest is pinned", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.thread.scrollTop = -60;
    fake.fireMutation();
    expect(fake.state.scrollTop).toBe(0);
    expect(cs.atLatest()).toBe(true);
  });
});
