import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import { useRef } from "react";
import {
  PageCrossSlideProvider,
  useSwipePageTransition,
  usePageCrossSlide,
  SWIPE_PAGE_COMMIT_MS,
  CROSS_SLIDE_ARMED_SLACK_MS,
} from "./useSwipePageTransition";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
import { parseRoute, taskHash } from "@/shared/lib/routes";
import PageStackBelow from "@/app/routes/PageStackBelow";

function touch(
  type: string,
  clientX: number,
  clientY = 40,
  target?: EventTarget,
  timeStamp?: number,
  fingers = 1,
): Event {
  const event = new Event(type, { bubbles: true, cancelable: true });
  const points = Array.from({ length: fingers }, () => ({ clientX, clientY }));
  Object.defineProperty(event, "touches", { value: points });
  Object.defineProperty(event, "changedTouches", { value: [{ clientX, clientY }] });
  if (target) Object.defineProperty(event, "target", { value: target });
  if (timeStamp !== undefined) Object.defineProperty(event, "timeStamp", { value: timeStamp });
  return event;
}

function BelowHarness({
  onRight,
  onLeft,
  commitRef,
}: {
  onRight?: () => void;
  onLeft?: () => void;
  commitRef?: { current: ((direction: "left" | "right") => void) | null };
}) {
  const ref = useRef<HTMLDivElement>(null);
  const { style, commit } = useSwipePageTransition(ref, { onRight, onLeft });
  if (commitRef) commitRef.current = commit;
  const crossSlide = usePageCrossSlide();
  const belowRoute = crossSlide?.belowActive ? parseRoute("#/") : null;
  return (
    <>
      <PageStackBelow route={belowRoute} chrome={null} nav={null}>
        <div data-testid="below-content">list</div>
      </PageStackBelow>
      <div ref={ref} data-testid="swipe-target" style={style} />
    </>
  );
}

function recordTransforms(el: HTMLElement): string[] {
  const seen: string[] = [];
  const probe = document.createElement("div");
  const transformOf = (styleText: string | null) => {
    probe.setAttribute("style", styleText ?? "");
    return probe.style.transform;
  };
  new MutationObserver((records) => {
    for (const [i, record] of records.entries()) {
      const next = records[i + 1];
      const value = next ? transformOf(next.oldValue) : el.style.transform;
      if (i === 0 && seen.length === 0) seen.push(transformOf(record.oldValue));
      if (seen.at(-1) !== value) seen.push(value);
    }
  }).observe(el, { attributes: true, attributeFilter: ["style"], attributeOldValue: true });
  return seen;
}

function translateXOf(transform: string): number {
  return Number(/translate3d\((-?[\d.]+)px/.exec(transform)?.[1]);
}

describe("useSwipePageTransition below layer motion (#1614)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    window.location.hash = taskHash("web/fix-login");
    while (gestureBusyGate.isBusy()) gestureBusyGate.end();
  });

  afterEach(() => {
    vi.useRealTimers();
    window.location.hash = "";
  });

  it("applies the below-layer progress and dim opacity at a mid-drag offset", async () => {
    const onRight = vi.fn();
    render(
      <PageCrossSlideProvider>
        <BelowHarness onRight={onRight} />
      </PageCrossSlideProvider>,
    );
    const node = screen.getByTestId("swipe-target");
    Object.defineProperty(node, "clientWidth", { value: 390, configurable: true });

    node.dispatchEvent(touch("touchstart", 40, 40, node, 1000));
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 60, 42, node, 1000));
    });
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 200, 42, node, 1000));
      await vi.advanceTimersByTimeAsync(16);
    });

    const below = screen.getByTestId("page-stack-below");
    const scrim = screen.getByTestId("page-stack-below-scrim");
    expect(node.style.transform).toBe("translate3d(140px, 0px, 0px)");
    const progress = 140 / 390;
    expect(below.style.transform).toBe(
      `translate3d(${-0.3 * 390 + 0.3 * 390 * progress}px, 0px, 0px)`,
    );
    expect(Number(scrim.style.opacity)).toBeCloseTo(0.1 * (1 - progress), 5);
  });

  it("settles the below layer and scrim to progress 1 with the commit", async () => {
    const onRight = vi.fn();
    render(
      <PageCrossSlideProvider>
        <BelowHarness onRight={onRight} />
      </PageCrossSlideProvider>,
    );
    const node = screen.getByTestId("swipe-target");
    Object.defineProperty(node, "clientWidth", { value: 390, configurable: true });

    await act(async () => {
      node.dispatchEvent(touch("touchstart", 40, 40, node, 1000));
    });
    const below = screen.getByTestId("page-stack-below");
    const transforms = recordTransforms(below);
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 90, 42, node, 1000));
      node.dispatchEvent(touch("touchmove", 150, 42, node, 1000));
      await vi.advanceTimersByTimeAsync(16);
      node.dispatchEvent(touch("touchend", 150, 42, node, 1000));
      await vi.advanceTimersByTimeAsync(1);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(transforms.some((t) => translateXOf(t) > -117 && translateXOf(t) < 0)).toBe(true);
    expect(transforms.slice(1)).not.toContain("");
    expect(below.style.transition).toMatch(/^transform \d+ms var\(--ease-spring\)$/);
    const scrim = screen.getByTestId("page-stack-below-scrim");
    expect(below.style.transform).toBe("translate3d(0px, 0px, 0px)");
    expect(scrim.style.opacity).toBe("0");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 40 + CROSS_SLIDE_ARMED_SLACK_MS + 50);
    });
    expect(screen.queryByTestId("page-stack-below")).toBeNull();
  });

  it("slides the below layer in from -30% on a tap back pop (#1615)", async () => {
    window.location.hash = taskHash("web/fix-login");
    const commitRef: { current: ((direction: "left" | "right") => void) | null } = { current: null };
    render(
      <PageCrossSlideProvider>
        <BelowHarness onRight={vi.fn()} commitRef={commitRef} />
      </PageCrossSlideProvider>,
    );
    const node = screen.getByTestId("swipe-target");
    Object.defineProperty(node, "clientWidth", { value: 390, configurable: true });

    await act(async () => {
      commitRef.current?.("right");
    });
    const below = screen.getByTestId("page-stack-below");
    const transforms = recordTransforms(below);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(transforms).toContain("translate3d(-117px, 0px, 0px)");
    expect(transforms.indexOf("translate3d(-117px, 0px, 0px)")).toBeLessThan(
      transforms.lastIndexOf("translate3d(0px, 0px, 0px)"),
    );
    expect(transforms.at(-1)).toBe("translate3d(0px, 0px, 0px)");
  });

  it("settles the below layer and scrim to progress 0 with the spring-back", async () => {
    const onRight = vi.fn();
    render(
      <PageCrossSlideProvider>
        <BelowHarness onRight={onRight} />
      </PageCrossSlideProvider>,
    );
    const node = screen.getByTestId("swipe-target");
    Object.defineProperty(node, "clientWidth", { value: 390, configurable: true });

    await act(async () => {
      node.dispatchEvent(touch("touchstart", 40, 40, node, 1000));
    });
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 70, 42, node, 1000));
      node.dispatchEvent(touch("touchmove", 80, 42, node, 2000));
      node.dispatchEvent(touch("touchend", 80, 42, node, 2000));
    });

    const below = screen.getByTestId("page-stack-below");
    const scrim = screen.getByTestId("page-stack-below-scrim");
    expect(below.style.transform).toBe("translate3d(-117px, 0px, 0px)");
    expect(scrim.style.opacity).toBe("0.1");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
    });
    expect(screen.queryByTestId("page-stack-below")).toBeNull();
  });
});
