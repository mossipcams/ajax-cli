import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import { useRef } from "react";
import {
  PageCrossSlideProvider,
  useSwipePageTransition,
  usePageCrossSlide,
  computeSwipeCommitDurationMs,
  scheduleCrossSlideAnimatingFlip,
  SERIAL_SWIPE_COMMIT_BUDGET_MS,
  SWIPE_PAGE_COMMIT_MS,
  CROSS_SLIDE_ARMED_SLACK_MS,
  LIST_BACK_SETTLE_CAP_MS,
  type PageCrossSlideContextValue,
} from "./useSwipePageTransition";
import { crossSlideRemainingPx, crossSlideLeavingTarget } from "@/shared/gestures/navigateSwipe";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
import { parseRoute, sessionHash, taskDiffHash, taskHash } from "@/shared/lib/routes";
import { navigateHashBack } from "@/shared/lib/swipeEnter";
import PageStackBelow from "@/app/routes/PageStackBelow";

type BeginCommit = PageCrossSlideContextValue["beginCommit"];
type CommitParams = Parameters<BeginCommit>[0];
const PAGE_WIDTH = 390;

function touch(type: string, clientX: number, clientY = 40, target?: EventTarget, timeStamp?: number): Event {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperty(event, "touches", { value: [{ clientX, clientY }] });
  Object.defineProperty(event, "changedTouches", { value: [{ clientX, clientY }] });
  if (target) Object.defineProperty(event, "target", { value: target });
  if (timeStamp !== undefined) Object.defineProperty(event, "timeStamp", { value: timeStamp });
  return event;
}

function mountBelow(commitRef?: { current: ((direction: "left" | "right") => void) | null }) {
  function BelowHarness() {
    const ref = useRef<HTMLDivElement>(null);
    const crossSlide = usePageCrossSlide();
    const { style, commit } = useSwipePageTransition(ref, { onRight: vi.fn() });
    if (commitRef) commitRef.current = commit;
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
  render(<PageCrossSlideProvider><BelowHarness /></PageCrossSlideProvider>);
  const node = screen.getByTestId("swipe-target");
  Object.defineProperty(node, "clientWidth", { value: PAGE_WIDTH, configurable: true });
  return node;
}

function mountRelease() {
  const beginCommitRef: { current: BeginCommit | null } = { current: null };
  function Probe() {
    const crossSlide = usePageCrossSlide();
    beginCommitRef.current = crossSlide?.beginCommit ?? null;
    return <div data-testid="leaving-pane" style={crossSlide?.paneStyle("leaving")} />;
  }
  render(<PageCrossSlideProvider><Probe /></PageCrossSlideProvider>);
  return beginCommitRef;
}

function commitParams(dragX: number, navigate: () => void, fromRoute: string): CommitParams {
  return {
    direction: "right",
    dragX,
    pageWidth: PAGE_WIDTH,
    fromRoute,
    swipeOutcome: {
      direction: "right",
      duration_ms: 120,
      distance_px: 200,
      completed: true,
      cancelled: false,
      release_velocity_px_per_ms: 0.8,
      to_route: "#/",
    },
    navigate,
  };
}

function recordTransforms(el: HTMLElement) {
  const seen: string[] = [];
  const probe = document.createElement("div");
  const tx = (s: string | null) => { probe.setAttribute("style", s ?? ""); return probe.style.transform; };
  new MutationObserver((records) => {
    for (const [i, record] of records.entries()) {
      const value = records[i + 1] ? tx(records[i + 1].oldValue) : el.style.transform;
      if (i === 0 && !seen.length) seen.push(tx(record.oldValue));
      if (seen.at(-1) !== value) seen.push(value);
    }
  }).observe(el, { attributes: true, attributeFilter: ["style"], attributeOldValue: true });
  return seen;
}

const txX = (t: string) => Number(/translate3d\((-?[\d.]+)px/.exec(t)?.[1]);

beforeEach(() => { vi.useFakeTimers(); while (gestureBusyGate.isBusy()) gestureBusyGate.end(); });
afterEach(() => { vi.useRealTimers(); window.location.hash = ""; });

describe("useSwipePageTransition motion", () => {
  it("swipe commit timing documents budget, shortens at velocity, and schedules flip", () => {
    expect(SERIAL_SWIPE_COMMIT_BUDGET_MS).toBe(440);
    const remaining = crossSlideRemainingPx("left", -64, PAGE_WIDTH);
    const crossSlideMs = computeSwipeCommitDurationMs(remaining, 0);
    expect(crossSlideMs).toBeLessThanOrEqual(SWIPE_PAGE_COMMIT_MS);
    expect(crossSlideMs).toBeLessThan(SERIAL_SWIPE_COMMIT_BUDGET_MS);
    const flickMs = computeSwipeCommitDurationMs(remaining, 2.5);
    expect(flickMs).toBeLessThan(crossSlideMs);
    expect(flickMs).toBeGreaterThanOrEqual(80);
    const callback = vi.fn();
    scheduleCrossSlideAnimatingFlip(callback);
    expect(callback).not.toHaveBeenCalled();
    vi.runOnlyPendingTimers();
    expect(callback).toHaveBeenCalledOnce();
  });

  it("applies below-layer progress and dim opacity at a mid-drag offset (#1614)", async () => {
    window.location.hash = taskHash("web/fix-login");
    const node = mountBelow();
    node.dispatchEvent(touch("touchstart", 40, 40, node, 1000));
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 60, 42, node, 1000));
      node.dispatchEvent(touch("touchmove", 200, 42, node, 1000));
      await vi.advanceTimersByTimeAsync(16);
    });
    const progress = 140 / PAGE_WIDTH;
    expect(node.style.transform).toBe("translate3d(140px, 0px, 0px)");
    expect(screen.getByTestId("page-stack-below").style.transform).toBe(
      `translate3d(${-0.3 * PAGE_WIDTH + 0.3 * PAGE_WIDTH * progress}px, 0px, 0px)`,
    );
    expect(Number(screen.getByTestId("page-stack-below-scrim").style.opacity)).toBeCloseTo(
      0.1 * (1 - progress),
      5,
    );
  });

  it("settles below layer to progress 1 with the commit (#1614)", async () => {
    window.location.hash = taskHash("web/fix-login");
    const node = mountBelow();
    await act(async () => { node.dispatchEvent(touch("touchstart", 40, 40, node, 1000)); });
    const below = screen.getByTestId("page-stack-below");
    const transforms = recordTransforms(below);
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 90, 42, node, 1000));
      node.dispatchEvent(touch("touchmove", 150, 42, node, 1000));
      await vi.advanceTimersByTimeAsync(16);
      node.dispatchEvent(touch("touchend", 150, 42, node, 1000));
      await vi.advanceTimersByTimeAsync(51);
    });
    expect(transforms.some((t) => txX(t) > -117 && txX(t) < 0)).toBe(true);
    expect(transforms.slice(1)).not.toContain("");
    expect(below.style.transition).toMatch(/^transform \d+ms var\(--ease-spring\)$/);
    expect(below.style.transform).toBe("translate3d(0px, 0px, 0px)");
    expect(screen.getByTestId("page-stack-below-scrim").style.opacity).toBe("0");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 40 + CROSS_SLIDE_ARMED_SLACK_MS + 50);
    });
    expect(screen.queryByTestId("page-stack-below")).toBeNull();
  });

  it("slides below layer in from -30% on tap back pop (#1615)", async () => {
    window.location.hash = taskHash("web/fix-login");
    const commitRef: { current: ((d: "left" | "right") => void) | null } = { current: null };
    mountBelow(commitRef);
    await act(async () => { commitRef.current?.("right"); });
    const transforms = recordTransforms(screen.getByTestId("page-stack-below"));
    await act(async () => { await vi.advanceTimersByTimeAsync(50); });
    expect(transforms).toContain("translate3d(-117px, 0px, 0px)");
    expect(transforms.indexOf("translate3d(-117px, 0px, 0px)")).toBeLessThan(
      transforms.lastIndexOf("translate3d(0px, 0px, 0px)"),
    );
    expect(transforms.at(-1)).toBe("translate3d(0px, 0px, 0px)");
  });

  it("settles below layer to progress 0 with the spring-back (#1614)", async () => {
    window.location.hash = taskHash("web/fix-login");
    const node = mountBelow();
    await act(async () => { node.dispatchEvent(touch("touchstart", 40, 40, node, 1000)); });
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 70, 42, node, 1000));
      node.dispatchEvent(touch("touchmove", 80, 42, node, 2000));
      node.dispatchEvent(touch("touchend", 80, 42, node, 2000));
    });
    expect(screen.getByTestId("page-stack-below").style.transform).toBe("translate3d(-117px, 0px, 0px)");
    expect(screen.getByTestId("page-stack-below-scrim").style.opacity).toBe("0.1");
    await act(async () => { await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50); });
    expect(screen.queryByTestId("page-stack-below")).toBeNull();
  });

  it.each([
    ["task", taskHash("web/fix-login")],
    ["session", sessionHash("web/fix-login")],
  ])("starts leaving pane animating on %s back without hashchange (#1763)", (_label, hash) => {
    window.location.hash = hash;
    const navigate = vi.fn();
    const begin = mountRelease();
    act(() => { begin.current!(commitParams(200, navigate, hash)); });
    const pane = screen.getByTestId("leaving-pane");
    expect(pane.style.transition).toContain("transform");
    expect(pane.style.transform).toBe(`translate3d(${crossSlideLeavingTarget("right", PAGE_WIDTH)}px, 0px, 0px)`);
    expect(navigate).toHaveBeenCalledOnce();
  });

  it("does not advance to animating before hashchange on workspace-to-workspace back (#1763)", () => {
    window.location.hash = taskDiffHash("web/fix-login");
    history.replaceState({ ajaxPrevHash: taskHash("web/fix-login") }, "");
    const back = vi.spyOn(history, "back").mockImplementation(() => {});
    const begin = mountRelease();
    try {
      act(() => { begin.current!(commitParams(200, back as unknown as () => void, window.location.hash)); });
      const pane = screen.getByTestId("leaving-pane");
      expect(pane.style.transition).toBe("none");
      expect(pane.style.transform).toBe("translate3d(200px, 0px, 0px)");
      expect(back).toHaveBeenCalledOnce();
    } finally { back.mockRestore(); }
  });

  it("does not finish via settle fallback before animating on list back (#1763)", () => {
    window.location.hash = taskHash("web/fix-login");
    const begin = mountRelease();
    act(() => { begin.current!(commitParams(200, vi.fn(), window.location.hash)); });
    const pane = screen.getByTestId("leaving-pane");
    expect(pane.style.transition).toContain("transform");
    expect(gestureBusyGate.isBusy()).toBe(true);
    expect(pane.style.transform).toMatch(/^translate3d\(\d+px, 0px, 0px\)$/);
    expect(pane.style.transform).not.toBe("translate3d(200px, 0px, 0px)");
  });

  it("finishes via hard cap when hashchange never lands (#1763)", async () => {
    window.location.hash = taskHash("web/fix-login");
    history.replaceState({ ajaxPrevHash: "#/" }, "");
    const back = vi.spyOn(history, "back").mockImplementation(() => {});
    const begin = mountRelease();
    try {
      act(() => {
        begin.current!(commitParams(200, () => navigateHashBack("#/"), window.location.hash));
      });
      expect(gestureBusyGate.isBusy()).toBe(true);
      await act(async () => { await vi.advanceTimersByTimeAsync(LIST_BACK_SETTLE_CAP_MS); });
      expect(gestureBusyGate.isBusy()).toBe(false);
    } finally { back.mockRestore(); }
  });

  it("ignores bubbled transitionend from descendants (#1794)", () => {
    window.location.hash = taskHash("web/fix-login");
    const beginCommitRef: { current: BeginCommit | null } = { current: null };
    const crossSlideRef: { current: PageCrossSlideContextValue | null } = { current: null };
    const dragX = 200;

    function CrossSlideProbe() {
      const crossSlide = usePageCrossSlide();
      crossSlideRef.current = crossSlide;
      if (beginCommitRef) beginCommitRef.current = crossSlide?.beginCommit ?? null;
      return (
        <div data-testid="entering-pane" onTransitionEnd={crossSlide?.onEnteringTransitionEnd}>
          <span data-testid="entering-child" />
        </div>
      );
    }

    render(
      <PageCrossSlideProvider>
        <CrossSlideProbe />
      </PageCrossSlideProvider>,
    );

    act(() => {
      beginCommitRef.current!(commitParams(dragX, vi.fn(), window.location.hash));
    });

    const crossSlide = crossSlideRef.current!;
    const pane = screen.getByTestId("entering-pane");
    const child = screen.getByTestId("entering-child");

    expect(crossSlide.isBusy()).toBe(true);

    child.dispatchEvent(
      new TransitionEvent("transitionend", { propertyName: "transform", bubbles: true }),
    );
    expect(crossSlide.isBusy()).toBe(true);

    pane.dispatchEvent(
      new TransitionEvent("transitionend", { propertyName: "transform", bubbles: true }),
    );
    expect(crossSlide.isBusy()).toBe(false);
  });
});
