import { describe, expect, it } from "vitest";
import { createChatScroll } from "./chatScroll";
import { addChildren, childAt, makeFake, makeRowAt, readingSetup, relayout, replaceChild, setChildHeight, setHeight } from "./chatScroll.testHelpers";

describe("chatScroll layout", () => {
  it("append below keeps the reading row in place (#1716)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    makeRowAt(fake, "r5", 5, 100);
    fake.fireMutation();
    expect(fake.rect("r1").top).toBe(before);
  });

  it("growth above keeps the reading row in place", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    makeRowAt(fake, "new", 0, 100);
    fake.fireMutation();
    expect(fake.rect("r1").top).toBe(before);
  });

  it("collapse below keeps the reading row in place", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    setHeight(fake, "r4", 40);
    relayout(fake);
    fake.fireMutation();
    expect(fake.rect("r1").top).toBe(before);
  });

  it("collapse below larger than the room left lands at the latest", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-100);
    setHeight(fake, "r2", 50);
    setHeight(fake, "r3", 0);
    setHeight(fake, "r4", 0);
    relayout(fake);
    fake.fireMutation();
    fake.thread.dispatchEvent(new Event("scroll"));
    expect(Math.abs(fake.state.scrollTop)).toBeLessThanOrEqual(16);
    expect(cs.atLatest()).toBe(true);
  });

  it("growth without a DOM change keeps the reading row in place", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    setHeight(fake, "r4", 180);
    relayout(fake);
    fake.fireResize();
    expect(fake.rect("r1").top).toBe(before);
  });

  it("head grows and shrinks, moving the thread top and height (#1636)", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    fake.state.top = 40;
    fake.state.clientHeight = 280;
    relayout(fake);
    fake.fireResize();
    expect(fake.rect("r1").top).toBe(before);
    fake.state.top = 0;
    fake.state.clientHeight = 300;
    relayout(fake);
    fake.fireResize();
    expect(fake.rect("r1").top).toBe(before);
  });

  it("rows above removed while at the oldest edge does not move the text", () => {
    const fake = makeFake(6);
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-300);
    const first = fake.row("r0");
    fake.heights.delete(first);
    first.remove();
    const second = fake.row("r1");
    fake.heights.delete(second);
    second.remove();
    fake.thread.scrollTop = -300;
    fake.thread.dispatchEvent(new Event("scroll"));
    expect(fake.state.scrollTop).toBe(-100);
    expect(fake.rect("r2").top).toBe(0);
  });

  it("reader scrolls 30px while 200px arrives in the same frame, observer first", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    fake.thread.scrollTop = fake.state.scrollTop + 30;
    makeRowAt(fake, "r5", 5, 200);
    fake.fireMutation();
    fake.thread.dispatchEvent(new Event("scroll"));
    expect(fake.rect("r1").top).toBe(before - 30);
  });

  it("reader scrolls 30px while 200px arrives in the same frame, scroll event first", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    fake.thread.scrollTop = fake.state.scrollTop + 30;
    makeRowAt(fake, "r5", 5, 200);
    fake.thread.dispatchEvent(new Event("scroll"));
    fake.fireMutation();
    expect(fake.rect("r1").top).toBe(before - 30);
  });

  it("50 rounds of 0.4px layout noise do not add up", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    for (let i = 1; i <= 50; i++) {
      setHeight(fake, "r4", 100 + i * 0.4);
      relayout(fake);
      fake.fireMutation();
    }
    expect(Math.abs(fake.rect("r1").top - before)).toBeLessThanOrEqual(1);
  });

  it("anchor block replaced by a new element with the same row id", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    const before = readingSetup(fake);
    const old = fake.row("r1");
    fake.heights.delete(old);
    old.remove();
    makeRowAt(fake, "r1", 1, 100);
    makeRowAt(fake, "r5", 5, 100);
    fake.fireMutation();
    expect(fake.rect("r1").top).toBe(before);
  });

  it("growth above keeps the reading row in place for each trigger separately", () => {
    const triggers = ["mutation", "resize", "settle"] as const;
    for (const trigger of triggers) {
      const fake = makeFake();
      const cs = createChatScroll();
      cs.attach(fake.thread, fake.inner, "k");
      const before = readingSetup(fake);
      makeRowAt(fake, "new", 0, 100);
      const fire = (): void => {
        if (trigger === "mutation") {
          fake.fireMutation();
        } else if (trigger === "resize") {
          fake.fireResize();
        } else {
          cs.settle();
        }
      };
      fire();
      expect(fake.rect("r1").top).toBe(before);
      fire();
      expect(fake.rect("r1").top).toBe(before);
    }
  });

  it("a last row filling the screen keeps its top when it grows at its end", () => {
    const fake = makeFake(1, 900, 300);
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-300);
    const before = fake.rect("r0").top;
    setHeight(fake, "r0", 1100);
    relayout(fake);
    fake.fireResize();
    expect(fake.rect("r0").top).toBe(before);
  });

  it("narrowing keeps the first row that started on screen in place", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-50);
    const before = fake.rect("r2").top;
    for (const id of ["r0", "r1", "r2", "r3", "r4"]) {
      setHeight(fake, id, 150);
    }
    relayout(fake);
    fake.fireResize();
    expect(fake.rect("r2").top).toBe(before);
  });

  it("pinning when WebKit lands off by one ends at zero", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    let writes = 0;
    Object.defineProperty(fake.thread, "scrollTop", {
      configurable: true,
      get: () => fake.state.scrollTop,
      set: (value: number) => {
        const total = Array.from(fake.heights.values()).reduce((sum, height) => sum + height, 0);
        fake.state.scrollTop = Math.min(0, Math.max(-Math.max(0, total - fake.state.clientHeight), value));
        if (value === 0 && writes === 0) {
          writes++;
          fake.state.scrollTop = -1;
        }
        fake.layout();
      },
    });
    fake.state.scrollTop = -100;
    cs.attach(fake.thread, fake.inner, "k");
    expect(fake.state.scrollTop).toBe(0);
    expect(writes).toBe(1);
    cs.toLatest();
    expect(fake.state.scrollTop).toBe(0);
  });

  it("pinned, keyboard open and close with a real resize stays at zero", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    expect(fake.state.scrollTop).toBe(0);
    fake.state.clientHeight = 150;
    relayout(fake);
    cs.setKeyboardOpen(true);
    fake.fireResize();
    expect(fake.state.scrollTop).toBe(0);
    expect(cs.atLatest()).toBe(true);
    fake.state.clientHeight = 300;

    relayout(fake);
    cs.setKeyboardOpen(false);
    fake.fireResize();
    expect(fake.state.scrollTop).toBe(0);
    expect(cs.atLatest()).toBe(true);
  });

  it("pulling past the oldest message is left alone and settles where it was", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    fake.scrollTo(-200);
    const before = fake.rect("r0").top;
    fake.state.scrollTop = -260;
    fake.layout();
    fake.thread.dispatchEvent(new Event("scroll"));
    expect(fake.state.scrollTop).toBe(-260);
    fake.fireMutation();
    expect(fake.state.scrollTop).toBe(-260);
    fake.state.scrollTop = -200;
    fake.layout();
    fake.thread.dispatchEvent(new Event("scroll"));
    expect(fake.state.scrollTop).toBe(-200);
    expect(fake.rect("r0").top).toBe(before);
  });

  it("a replaced block inside the same row is followed again", () => {
    const fake = makeFake();
    const cs = createChatScroll();
    cs.attach(fake.thread, fake.inner, "k");
    addChildren(fake, "r0", [100, 100]);
    fake.scrollTo(-250);
    const before = childAt(fake, "r0", 1).getBoundingClientRect().top;
    const replacement = replaceChild(fake, "r0", 1, 100);
    fake.fireMutation();
    expect(replacement.getBoundingClientRect().top).toBe(before);
    setChildHeight(fake, "r0", 0, 150);
    relayout(fake);
    fake.fireResize();
    expect(replacement.getBoundingClientRect().top).toBe(before);
  });
});
