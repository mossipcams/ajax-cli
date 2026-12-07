import { describe, it, expect, vi } from "vitest";
import { renderHook } from "@testing-library/react";
import { usePullToRefresh } from "./usePullToRefresh";
import { PULL_THRESHOLD } from "@/shared/gestures/pullToRefresh";

function touch(type: string, clientY: number): Event {
  const event = new Event(type, { bubbles: true });
  Object.defineProperty(event, "touches", { value: [{ clientY }] });
  return event;
}

function mountPull(onRefresh: ReturnType<typeof vi.fn>, onDistance?: ReturnType<typeof vi.fn>) {
  const { result } = renderHook(() =>
    usePullToRefresh({ onRefresh, onDistance, scrollTop: () => 0 }),
  );
  const node = document.createElement("div");
  result.current(node);
  return { node, setRef: result.current };
}

function pull(node: HTMLElement, distance: number) {
  node.dispatchEvent(touch("touchstart", 0));
  node.dispatchEvent(touch("touchmove", distance));
  node.dispatchEvent(new Event("touchend"));
}

describe("usePullToRefresh", () => {
  it("reports resisted distance and fires onRefresh when pull passes threshold", async () => {
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    const onRefresh = vi.fn(() => pending);
    const onDistance = vi.fn();
    const { node } = mountPull(onRefresh, onDistance);
    node.dispatchEvent(touch("touchstart", 0));
    node.dispatchEvent(touch("touchmove", PULL_THRESHOLD * 4));
    expect(onDistance).toHaveBeenCalled();
    expect(onDistance.mock.calls.at(-1)?.[0] as number).toBeGreaterThanOrEqual(PULL_THRESHOLD);
    node.dispatchEvent(new Event("touchend"));
    expect(onRefresh).toHaveBeenCalledTimes(1);
    expect(onDistance).toHaveBeenLastCalledWith(PULL_THRESHOLD, false);
    release();
    await pending;
    expect(onDistance).toHaveBeenLastCalledWith(0, false);
  });

  it("closes below threshold, detaches on ref clear, and guards in-flight refresh", async () => {
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    const onRefresh = vi.fn(() => pending);
    const onDistance = vi.fn();
    const below = mountPull(onRefresh, onDistance);
    pull(below.node, 10);
    expect(onDistance).toHaveBeenLastCalledWith(0, false);
    expect(onRefresh).not.toHaveBeenCalled();
    below.setRef(null);
    pull(below.node, PULL_THRESHOLD * 4);
    expect(onRefresh).not.toHaveBeenCalled();
    const armed = mountPull(onRefresh);
    pull(armed.node, PULL_THRESHOLD * 4);
    pull(armed.node, PULL_THRESHOLD * 4);
    expect(onRefresh).toHaveBeenCalledTimes(1);
    release();
    await pending;
  });
});