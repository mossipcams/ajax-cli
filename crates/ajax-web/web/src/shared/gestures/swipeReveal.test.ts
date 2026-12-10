import { describe, it, expect } from "vitest";
import {
  swipeStart, swipeMove, swipeEnd, SWIPE_REVEAL_WIDTH, SWIPE_REVEAL_WIDTH_VAR, SWIPE_TRIGGER, REVEAL_AUTO_HIDE_MS,
} from "./swipeReveal";

describe("swipe-to-reveal gesture", () => {
  it("ignores predominantly vertical drags so the list can still scroll", () => {
    const state = swipeMove(swipeStart(), -10, -40);
    expect(state.engaged).toBe(false);
    expect(state.offset).toBe(0);
  });

  it("engages horizontally, clamps offset, ignores rightward swipe, and snaps on release", () => {
    const open = swipeMove(swipeStart(), -40, -4);
    expect(open.engaged).toBe(true);
    expect(open.offset).toBeGreaterThan(0);
    expect(swipeMove(swipeStart(), -500, 0).offset).toBe(SWIPE_REVEAL_WIDTH);
    expect(swipeMove(swipeStart(), 80, 0).offset).toBe(0);
    expect(swipeEnd(swipeMove(swipeStart(), -SWIPE_REVEAL_WIDTH, 0))).toEqual({
      open: true,
      offset: SWIPE_REVEAL_WIDTH,
    });
    expect(swipeEnd(swipeMove(swipeStart(), -(SWIPE_TRIGGER - 1), 0))).toEqual({ open: false, offset: 0 });
  });

  it("#1648 continues the offset from the engage point so the first engaged move does not jump", () => {
    const first = swipeMove(swipeStart(), -10, 0);
    expect(first.engaged).toBe(true);
    expect(first.offset).toBe(2);
    expect(swipeMove(swipeStart(), -8, 0).offset).toBe(0);
  });

  it("closes from an open offset on a rightward swipe", () => {
    const mid = swipeMove(swipeStart(SWIPE_REVEAL_WIDTH), 80, 0);
    expect(mid.engaged).toBe(true);
    expect(mid.offset).toBe(SWIPE_REVEAL_WIDTH - (80 - 8));
    expect(swipeEnd(swipeMove(swipeStart(SWIPE_REVEAL_WIDTH), SWIPE_REVEAL_WIDTH, 0))).toEqual({
      open: false,
      offset: 0,
    });
  });

  it("exports constants and reserves enough width for the confirming Drop label", () => {
    expect(REVEAL_AUTO_HIDE_MS).toBe(10_000);
    expect(SWIPE_REVEAL_WIDTH_VAR).toBe("--task-row-reveal-width");
    expect(SWIPE_REVEAL_WIDTH).toBeGreaterThanOrEqual(148);
  });
});