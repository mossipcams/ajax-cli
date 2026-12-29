import { describe, expect, it } from "vitest";
import { anchorDrift, pickAnchor, placeDrift, savePlace } from "./readingAnchor";

function rectFor(el: Element, top: number, height: number): void {
  Object.defineProperty(el, "getBoundingClientRect", {
    configurable: true,
    value: (): DOMRect => ({
      top,
      bottom: top + height,
      left: 0,
      right: 100,
      width: 100,
      height,
      x: 0,
      y: top,
      toJSON: () => ({}),
    }),
  });
}

function makeThread(top: number, height: number): HTMLElement {
  const thread = document.createElement("div");
  rectFor(thread, top, height);
  return thread;
}

function row(thread: HTMLElement, id: string, top: number, height: number): HTMLElement {
  const el = document.createElement("div");
  el.setAttribute("data-row-id", id);
  rectFor(el, top, height);
  thread.appendChild(el);
  return el;
}

describe("pickAnchor", () => {
  it("binary search finds the first row below the thread top", () => {
    const thread = makeThread(100, 300);
    row(thread, "r0", 0, 50);
    row(thread, "r1", 50, 50);
    row(thread, "r2", 100, 50);
    row(thread, "r3", 150, 50);
    row(thread, "r4", 200, 50);
    const anchor = pickAnchor(thread);
    expect(anchor?.rowId).toBe("r2");
    expect(anchor?.rowTop).toBe(100);
    expect(anchor?.block).toBe(thread.children[2]);
  });

  it("falls back to the last row when every row is above the top", () => {
    const thread = makeThread(500, 300);
    row(thread, "r0", 0, 50);
    row(thread, "r1", 50, 50);
    expect(pickAnchor(thread)?.rowId).toBe("r1");
  });

  it("descends into a paragraph", () => {
    const thread = makeThread(0, 300);
    const r = row(thread, "r0", 0, 100);
    const p = document.createElement("p");
    rectFor(p, 0, 100);
    r.appendChild(p);
    const anchor = pickAnchor(thread);
    expect(anchor?.block).toBe(p);
    expect(anchor?.top).toBe(0);
  });

  it("descends past a non-block wrapper into a paragraph", () => {
    const thread = makeThread(0, 300);
    const r = row(thread, "r0", 0, 100);
    const wrap = document.createElement("div");
    rectFor(wrap, 0, 100);
    const p = document.createElement("p");
    rectFor(p, 0, 100);
    wrap.appendChild(p);
    r.appendChild(wrap);
    expect(pickAnchor(thread)?.block).toBe(p);
  });

  it("stops at a block taller than the screen", () => {
    const thread = makeThread(100, 300);
    const r = row(thread, "r0", 50, 1000);
    const p = document.createElement("p");
    rectFor(p, 0, 1000);
    r.appendChild(p);
    const anchor = pickAnchor(thread);
    expect(anchor?.block).toBe(p);
    expect(anchor?.top).toBe(0);
  });

  it("skips a cut-off paragraph in the first row for a block that starts on screen", () => {
    const thread = makeThread(100, 300);
    const first = row(thread, "r0", 50, 100);
    const cutOff = document.createElement("p");
    rectFor(cutOff, 50, 100);
    first.appendChild(cutOff);
    const second = row(thread, "r1", 150, 100);
    const onScreen = document.createElement("p");
    rectFor(onScreen, 150, 100);
    second.appendChild(onScreen);
    const anchor = pickAnchor(thread);
    expect(anchor?.block).toBe(onScreen);
    expect(anchor?.rowId).toBe("r1");
    expect(anchor?.rowTop).toBe(150);
  });

  it("picks the first paragraph that starts on screen over a footer", () => {
    const thread = makeThread(100, 300);
    const r = row(thread, "r0", 50, 300);
    const body = document.createElement("div");
    rectFor(body, 50, 300);
    const cutOff = document.createElement("p");
    rectFor(cutOff, 50, 100);
    const onScreen = document.createElement("p");
    rectFor(onScreen, 150, 100);
    const footer = document.createElement("p");
    rectFor(footer, 250, 100);
    body.appendChild(cutOff);
    body.appendChild(onScreen);
    body.appendChild(footer);
    r.appendChild(body);
    const anchor = pickAnchor(thread);
    expect(anchor?.block).toBe(onScreen);
    expect(anchor?.rowId).toBe("r0");
  });

  it("falls back to a single block that fills the screen", () => {
    const thread = makeThread(100, 300);
    const r = row(thread, "r0", 0, 1000);
    const p = document.createElement("p");
    rectFor(p, 0, 1000);
    r.appendChild(p);
    const anchor = pickAnchor(thread);
    expect(anchor?.block).toBe(p);
    expect(anchor?.rowId).toBe("r0");
  });

  it("returns null with no rows", () => {
    expect(pickAnchor(makeThread(0, 300))).toBeNull();
  });

  it("finds a row whose id contains quotes and brackets after its block is replaced", () => {
    const thread = makeThread(0, 300);
    const id = `a"b[c]d'e`;
    const first = row(thread, id, 0, 100);
    rectFor(thread, 0, 300);
    const anchor = pickAnchor(thread);
    expect(anchor?.rowId).toBe(id);
    first.remove();
    const replacement = row(thread, id, 20, 100);
    expect(anchorDrift(thread, anchor!)).toBe(20);
    expect(replacement.getAttribute("data-row-id")).toBe(id);
    const place = savePlace(thread, anchor!);
    expect(place.rowId).toBe(id);
    expect(placeDrift(thread, place)).toBe(20 - place.offset);
  });
});

describe("anchorDrift and places", () => {
  it("measures block movement and falls back to the row", () => {
    const thread = makeThread(0, 300);
    const r = row(thread, "r0", 10, 100);
    const anchor = pickAnchor(thread);
    expect(anchorDrift(thread, anchor!)).toBe(0);
    rectFor(r, 40, 100);
    expect(anchorDrift(thread, anchor!)).toBe(30);
    r.remove();
    expect(anchorDrift(thread, anchor!)).toBeNull();
    const replacement = row(thread, "r0", 55, 100);
    expect(anchorDrift(thread, anchor!)).toBe(45);
    expect(replacement.getAttribute("data-row-id")).toBe("r0");
  });

  it("saves and measures a place by row top offset", () => {
    const thread = makeThread(100, 300);
    row(thread, "r0", 0, 50);
    row(thread, "r1", 150, 50);
    const anchor = pickAnchor(thread);
    expect(anchor?.rowId).toBe("r1");
    const place = savePlace(thread, anchor!);
    expect(place).toEqual({ rowId: "r1", offset: 50 });
    expect(placeDrift(thread, place)).toBe(0);
    expect(placeDrift(thread, { rowId: "missing", offset: 0 })).toBeNull();
  });
});
