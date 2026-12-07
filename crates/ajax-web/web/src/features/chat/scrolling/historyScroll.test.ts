import { describe, it, expect } from "vitest";
import {
  anchorIsStale,
  autoLoadDecision,
  restoreScrollAfterTopGrowth,
  scrollHeightDelta,
  AUTO_LOAD_COOLDOWN_MS,
} from "./historyScroll";

function thread(scrollTop: number, scrollHeight: number, clientHeight: number): HTMLDivElement {
  const node = document.createElement("div");
  Object.defineProperty(node, "scrollHeight", { configurable: true, value: scrollHeight });
  Object.defineProperty(node, "clientHeight", { configurable: true, value: clientHeight });
  node.scrollTop = scrollTop;
  return node;
}

describe("historyScroll", () => {
  it.each([
    [1200, 1300, 100],
    [1200, 1200, 0],
  ])("scrollHeightDelta(%i, %i) -> %i", (before, after, expected) => {
    expect(scrollHeightDelta(before, after)).toBe(expected);
  });

  it.each([
    [-300, 1300, 400, -300, 1200, -300],
    [0, 500, 400, 0, 300, 0],
    [-120, 1100, 400, -120, 1200, -120],
  ])("restoreScrollAfterTopGrowth preserves scrollTop %i", (st, sh, ch, anchor, prevSh, expected) => {
    const el = thread(st, sh, ch);
    restoreScrollAfterTopGrowth(el, anchor, prevSh);
    expect(el.scrollTop).toBe(expected);
  });

  it.each([
    [1200, 1300, 0, true],
    [1200, 1200, 5, true],
    [1200, 1300, 3, false],
  ])("anchorIsStale(%i, %i, %i) -> %s", (anchor, sh, revealed, stale) => {
    expect(anchorIsStale(anchor, sh, revealed)).toBe(stale);
  });

  it("autoLoadDecision arms, respects cooldown, and disarms after fire", () => {
    expect(autoLoadDecision(thread(0, 300, 400), { armed: true, lastLoadAt: 0 }, true, 1000).shouldLoad).toBe(false);
    let step = autoLoadDecision(thread(0, 1200, 400), { armed: false, lastLoadAt: 0 }, true, 1000);
    expect(step.shouldLoad).toBe(false);
    expect(step.nextState.armed).toBe(true);
    step = autoLoadDecision(thread(-400, 1200, 400), step.nextState, true, 1000);
    expect(step.shouldLoad).toBe(false);
    step = autoLoadDecision(thread(-750, 1200, 400), step.nextState, true, AUTO_LOAD_COOLDOWN_MS + 10);
    expect(step.shouldLoad).toBe(true);
    expect(autoLoadDecision(thread(-750, 1200, 400), { armed: true, lastLoadAt: 1000 }, true, 1200).shouldLoad).toBe(false);
    const nearEdge = thread(-750, 1200, 400);
    step = autoLoadDecision(nearEdge, { armed: true, lastLoadAt: 0 }, true, AUTO_LOAD_COOLDOWN_MS + 10);
    expect(step.shouldLoad).toBe(true);
    expect(step.nextState.armed).toBe(false);
    step = autoLoadDecision(nearEdge, step.nextState, true, AUTO_LOAD_COOLDOWN_MS + 20);
    expect(step.shouldLoad).toBe(false);
    step = autoLoadDecision(thread(0, 1200, 400), step.nextState, true, AUTO_LOAD_COOLDOWN_MS + 30);
    expect(step.nextState.armed).toBe(true);
    expect(autoLoadDecision(nearEdge, step.nextState, true, AUTO_LOAD_COOLDOWN_MS * 2 + 30).shouldLoad).toBe(true);
  });
});