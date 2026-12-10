import { describe, it, expect } from "vitest";
import {
  sheetDismisses,
  sheetOffset,
  sheetReleaseVelocity,
  SHEET_DISMISS_THRESHOLD,
  SHEET_FLICK_VELOCITY,
} from "./sheetDrag";

describe("sheet drag-to-dismiss gesture", () => {
  it("tracks downward drag one to one and rubber-bands upward drag (#1616)", () => {
    expect(sheetOffset(40)).toBe(40);
    const up100 = sheetOffset(-100);
    expect(up100).toBeLessThan(0);
    expect(Math.abs(up100)).toBeGreaterThan(0);
    expect(Math.abs(up100)).toBeLessThan(100);
    expect(Math.abs(sheetOffset(-200))).toBeLessThan(2 * Math.abs(up100));
  });

  it.each([
    ["past distance threshold", SHEET_DISMISS_THRESHOLD, 0, true],
    ["before threshold at rest", SHEET_DISMISS_THRESHOLD - 10, 0.1, false],
    ["short fast downward flick (#1616)", 30, SHEET_FLICK_VELOCITY, true],
    ["upward release", 0, -2, false],
  ] as const)("%s", (_label, offset, velocity, dismisses) => {
    expect(sheetDismisses(offset, velocity)).toBe(dismisses);
  });

  it("measures release velocity from the last 100ms of samples", () => {
    const samples = [
      { t: 0, y: 0 },
      { t: 1300, y: 0 },
      { t: 1350, y: 15 },
      { t: 1400, y: 30 },
    ];
    expect(sheetReleaseVelocity(samples, 1400)).toBeCloseTo(0.3);
  });
});