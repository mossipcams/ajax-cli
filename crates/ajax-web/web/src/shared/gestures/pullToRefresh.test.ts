import { describe, it, expect } from "vitest";
import {
  pullStart,
  pullMove,
  pullEnd,
  PULL_THRESHOLD,
  PULL_MAX,
} from "./pullToRefresh";

describe("pull-to-refresh gesture", () => {
  it("only activates when the scroll container is at the top", () => {
    expect(pullStart(0).active).toBe(true);
    expect(pullStart(12).active).toBe(false);
  });

  it("applies rubber-band resistance, caps distance, arms past threshold, and ignores upward drag", () => {
    const resisted = pullMove(pullStart(0), 100);
    expect(resisted.distance).toBeGreaterThan(0);
    expect(resisted.distance).toBeLessThan(100);
    expect(pullMove(pullStart(0), 1000).distance).toBe(PULL_MAX);
    expect(pullMove(pullStart(0), 40).armed).toBe(false);
    const armed = pullMove(pullStart(0), 1000);
    expect(armed.armed).toBe(true);
    expect(armed.distance).toBeGreaterThanOrEqual(PULL_THRESHOLD);
    const upward = pullMove(pullStart(0), -50);
    expect(upward.distance).toBe(0);
    expect(upward.armed).toBe(false);
  });

  it("triggers on release only when armed", () => {
    expect(pullEnd(pullMove(pullStart(0), 1000)).triggered).toBe(true);
    expect(pullEnd(pullMove(pullStart(0), 20)).triggered).toBe(false);
    expect(pullEnd(pullMove(pullStart(40), 1000)).triggered).toBe(false);
  });
});