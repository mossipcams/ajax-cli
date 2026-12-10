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
import { crossSlideLeavingTarget } from "@/shared/gestures/navigateSwipe";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
import { taskHash } from "@/shared/lib/routes";
import {
  navigateHashBack,
  setSwipeEnterDirection,
} from "@/shared/lib/swipeEnter";
import {
  setTerminalDoubleTapPending,
  setTerminalSelecting,
} from "@/shared/lib/terminalSelecting";
import * as telemetry from "@/shared/lib/telemetry";

vi.mock("@/shared/lib/telemetry", async () => {
  const actual = await vi.importActual<typeof import("@/shared/lib/telemetry")>(
    "@/shared/lib/telemetry",
  );
  return {
    ...actual,
    captureSwipe: vi.fn(actual.captureSwipe),
    markNavigationStart: vi.fn(actual.markNavigationStart),
  };
});

vi.mock("@/shared/lib/swipeEnter", async () => {
  const actual = await vi.importActual<typeof import("@/shared/lib/swipeEnter")>(
    "@/shared/lib/swipeEnter",
  );
  return {
    ...actual,
    setSwipeEnterDirection: vi.fn(actual.setSwipeEnterDirection),
  };
});

const PAGE_WIDTH = 390;

type TouchStep = [type: string, x: number, y?: number, time?: number, fingers?: number];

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

function dispatchSteps(node: HTMLElement, steps: TouchStep[], target: EventTarget = node) {
  for (const [type, x, y = 42, time, fingers] of steps) {
    node.dispatchEvent(touch(type, x, y, target, time, fingers));
  }
}

function Harness({
  onLeft,
  onRight,
  commitRef,
  from_route,
  onRender,
}: {
  onLeft?: () => void;
  onRight?: () => void;
  commitRef?: { current: ((direction: "left" | "right") => void) | null };
  from_route?: string;
  onRender?: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  onRender?.();
  const { style, commit } = useSwipePageTransition(ref, { onLeft, onRight, from_route });
  if (commitRef) commitRef.current = commit;
  return <div ref={ref} data-testid="swipe-target" style={style} />;
}

function renderHarness(props: Parameters<typeof Harness>[0] = {}) {
  return render(
    <PageCrossSlideProvider>
      <Harness {...props} />
    </PageCrossSlideProvider>,
  );
}

function LeavingPaneProbe() {
  const crossSlide = usePageCrossSlide();
  return <div data-testid="leaving-pane" style={crossSlide?.paneStyle("leaving")} />;
}

function BelowActiveProbe() {
  const crossSlide = usePageCrossSlide();
  return (
    <div data-testid="below-active" data-below={crossSlide?.belowActive ? "true" : "false"} />
  );
}

function renderWithBelowProbe(props: Parameters<typeof Harness>[0] = {}) {
  return render(
    <PageCrossSlideProvider>
      <Harness {...props} />
      <BelowActiveProbe />
    </PageCrossSlideProvider>,
  );
}

function belowMounted(): boolean {
  return screen.getByTestId("below-active").dataset.below === "true";
}

function setPageWidth(node: HTMLElement) {
  Object.defineProperty(node, "clientWidth", { value: PAGE_WIDTH, configurable: true });
}

async function nextFrame() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(16);
  });
}

async function advanceCommit(extra = 50) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + extra);
  });
}

async function withIphoneRaf(run: () => Promise<void>) {
  const originalUserAgent = navigator.userAgent;
  const originalRaf = window.requestAnimationFrame;
  Object.defineProperty(navigator, "userAgent", {
    value: "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)",
    configurable: true,
  });
  window.requestAnimationFrame = vi.fn(() => 0) as typeof requestAnimationFrame;
  try {
    await run();
  } finally {
    Object.defineProperty(navigator, "userAgent", {
      value: originalUserAgent,
      configurable: true,
    });
    window.requestAnimationFrame = originalRaf;
  }
}

describe("useSwipePageTransition", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    window.location.hash = taskHash("web/fix-login");
    while (gestureBusyGate.isBusy()) gestureBusyGate.end();
    vi.mocked(setSwipeEnterDirection).mockClear();
    vi.mocked(telemetry.captureSwipe).mockClear();
    vi.mocked(telemetry.markNavigationStart).mockClear();
  });

  afterEach(() => {
    vi.useRealTimers();
    window.location.hash = "";
    delete document.documentElement.dataset.ajaxTerminalSelecting;
    delete document.documentElement.dataset.ajaxTerminalDoubleTapPending;
  });

  it("commits left after the slide animation", async () => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);

    dispatchSteps(node, [
      ["touchstart", 200, 40],
      ["touchmove", 120],
      ["touchmove", 80],
      ["touchend", 80],
    ]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
    });
    expect(onLeft).toHaveBeenCalledOnce();
    expect(telemetry.captureSwipe).toHaveBeenCalledWith(
      expect.objectContaining({
        direction: "left",
        completed: true,
        cancelled: false,
        page_width_px: 390,
        settle_ms: expect.any(Number),
        distance_px: expect.any(Number),
      }),
    );
  });

  it("ignores sub-dead-zone drags without telemetry", async () => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");

    dispatchSteps(node, [
      ["touchstart", 200, 40],
      ["touchmove", 180],
      ["touchend", 180],
    ]);
    await advanceCommit();
    expect(onLeft).not.toHaveBeenCalled();
    expect(node.style.transform).toBe("");
    expect(telemetry.captureSwipe).not.toHaveBeenCalled();
  });

  it("springs back without navigation when engaged but under commit", async () => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");

    dispatchSteps(node, [
      ["touchstart", 300, 40, 1000],
      ["touchmove", 250, 42, 1000],
      ["touchmove", 100, 42, 2000],
      ["touchend", 100, 42, 2000],
    ]);
    await advanceCommit();
    expect(onLeft).not.toHaveBeenCalled();
    expect(node.style.transform).toBe("");
    expect(telemetry.captureSwipe).toHaveBeenCalledWith(
      expect.objectContaining({
        completed: false,
        cancelled: true,
        page_width_px: expect.any(Number),
        settle_ms: expect.any(Number),
      }),
    );
  });

  it.each([
    [
      "slow drag past 50%",
      [
        ["touchstart", 300, 40, 1000],
        ["touchmove", 250, 42, 1000],
        ["touchmove", 50, 42, 2000],
        ["touchend", 50, 42, 2000],
      ],
    ],
    [
      "short fast flick",
      [
        ["touchstart", 300, 40, 1000],
        ["touchmove", 250, 42, 1000],
        ["touchmove", 200, 42, 1010],
        ["touchend", 200, 42, 1010],
      ],
    ],
    [
      "engaging move is last move",
      [
        ["touchstart", 200, 40],
        ["touchmove", 120],
        ["touchend", 120],
      ],
    ],
  ] as const)("commits left on %s", async (_label, steps) => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);
    dispatchSteps(node, steps);
    await advanceCommit();
    expect(onLeft).toHaveBeenCalledOnce();
  });

  it("springs back a release moving backward past 50% of the page width", async () => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);

    dispatchSteps(node, [
      ["touchstart", 300, 40, 1000],
      ["touchmove", 250, 42, 1000],
      ["touchmove", 40, 42, 2000],
      ["touchmove", 50, 42, 2010],
      ["touchend", 50, 42, 2010],
    ]);
    await advanceCommit();
    expect(onLeft).not.toHaveBeenCalled();
    expect(node.style.transform).toBe("");
  });

  it("engages a left-edge rightward swipe after 10px and tracks the finger 1:1", async () => {
    const onRight = vi.fn();
    renderHarness({ onRight });
    const node = screen.getByTestId("swipe-target");

    node.dispatchEvent(touch("touchstart", 40, 40, node));
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 49, 42, node));
    });
    expect(node.style.transform).toBe("");
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 50, 42, node));
    });
    expect(node.style.transform).toBe("");
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 70, 42, node));
    });
    await nextFrame();
    expect(node.style.transform).toBe("translate3d(20px, 0px, 0px)");
  });

  it("#1657 tracks engaged moves on the root without re-rendering the hook's owner", async () => {
    const onRender = vi.fn();
    renderHarness({ onRight: vi.fn(), onRender });
    const node = screen.getByTestId("swipe-target");
    dispatchSteps(node, [["touchstart", 40, 40], ["touchmove", 70]]);
    await nextFrame();
    onRender.mockClear();
    dispatchSteps(node, [["touchmove", 90], ["touchmove", 100], ["touchmove", 110]]);
    expect(onRender).not.toHaveBeenCalled();
    await nextFrame();
    expect(node.style.transform).toBe("translate3d(40px, 0px, 0px)");
  });

  it("#1657 a snap-back leaves no inline translate on the root after it settles", async () => {
    renderHarness({ onLeft: vi.fn() });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);
    dispatchSteps(node, [
      ["touchstart", 300, 40, 1000],
      ["touchmove", 250, 42, 1000],
      ["touchmove", 100, 42, 2000],
    ]);
    await nextFrame();
    expect(node.style.transform).toMatch(/^translate3d\(-\d+px, 0px, 0px\)$/);
    node.dispatchEvent(touch("touchend", 100, 42, node, 2000));
    expect(node.style.transform).toBe("");
    await advanceCommit();
    expect(node.style.transform).toBe("");
    expect(node.style.transition).toBe("");
  });

  it("#1657 a committed swipe hands the release position to the leaving pane and still navigates", async () => {
    const onLeft = vi.fn();
    render(
      <PageCrossSlideProvider>
        <Harness onLeft={onLeft} />
        <LeavingPaneProbe />
      </PageCrossSlideProvider>,
    );
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);
    dispatchSteps(node, [["touchstart", 200, 40], ["touchmove", 120], ["touchmove", 80]]);
    await nextFrame();
    const releaseTransform = node.style.transform;
    expect(releaseTransform).toMatch(/^translate3d\(-\d+px, 0px, 0px\)$/);
    act(() => {
      node.dispatchEvent(touch("touchend", 80, 42, node));
    });
    expect(onLeft).toHaveBeenCalledOnce();
    expect(screen.getByTestId("leaving-pane").style.transform).toBe(releaseTransform);
    expect(node.style.transform).toBe("");
    await advanceCommit();
    expect(onLeft).toHaveBeenCalledOnce();
  });

  it("keeps the 48px dead-zone for a mid-screen rightward drag", async () => {
    renderHarness({});
    const node = screen.getByTestId("swipe-target");

    node.dispatchEvent(touch("touchstart", 200, 40, node));
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 240, 42, node));
    });
    expect(node.style.transform).toBe("");
  });

  it("commits right programmatically once and ignores a second commit while settling", async () => {
    const onRight = vi.fn();
    const commitRef: { current: ((direction: "left" | "right") => void) | null } = {
      current: null,
    };
    renderHarness({ onRight, commitRef });
    setPageWidth(screen.getByTestId("swipe-target"));

    commitRef.current!("right");
    expect(onRight).toHaveBeenCalledOnce();
    commitRef.current!("right");
    await advanceCommit();
    expect(onRight).toHaveBeenCalledOnce();
  });

  it("does not commit right when the list route is already active (#1064)", async () => {
    window.location.hash = "#/";
    const onRight = vi.fn();
    renderHarness({ onRight, from_route: taskHash("web/fix-login") });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);

    await act(async () => {
      dispatchSteps(node, [
        ["touchstart", 40, 40],
        ["touchmove", 120],
        ["touchmove", 200],
        ["touchend", 200],
      ]);
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
    });
    expect(onRight).not.toHaveBeenCalled();
  });

  it("aborts an in-flight swipe when terminal text selecting becomes active", async () => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);

    node.dispatchEvent(touch("touchstart", 200, 40, node));
    setTerminalSelecting(true);
    dispatchSteps(node, [
      ["touchmove", 120],
      ["touchend", 120],
    ]);
    await advanceCommit();
    expect(onLeft).not.toHaveBeenCalled();
    expect(node.style.transform).toBe("");
    setTerminalSelecting(false);
  });

  it("commits navigation before the swipe surface unmounts", async () => {
    const onLeft = vi.fn();
    const { unmount } = renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);

    dispatchSteps(node, [
      ["touchstart", 200, 40],
      ["touchmove", 120],
      ["touchmove", 80],
      ["touchend", 80],
    ]);
    expect(onLeft).toHaveBeenCalledOnce();
    unmount();
    await advanceCommit();
    expect(onLeft).toHaveBeenCalledOnce();
  });

  it("does not arm swipe on terminal when a double-tap is pending", async () => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);

    const host = document.createElement("div");
    host.className = "terminal-host";
    node.appendChild(host);

    setTerminalDoubleTapPending(true);
    dispatchSteps(
      node,
      [
        ["touchstart", 200, 40],
        ["touchmove", 120],
        ["touchend", 120],
      ],
      host,
    );
    await advanceCommit();
    expect(onLeft).not.toHaveBeenCalled();
    expect(node.style.transform).toBe("");
    setTerminalDoubleTapPending(false);
  });

  it.each(["session-tool-output", "session-diff-body", "md-block", "md-table-wrap"])(
    "leaves touch scrolling to %s bodies (#1153)",
    async (className) => {
      const onLeft = vi.fn();
      renderHarness({ onLeft });
      const node = screen.getByTestId("swipe-target");
      const body = document.createElement("pre");
      body.className = className;
      node.appendChild(body);

      body.dispatchEvent(touch("touchstart", 200, 200, body));
      const move = touch("touchmove", 80, 120, body);
      body.dispatchEvent(move);
      body.dispatchEvent(touch("touchend", 80, 120, body));
      await advanceCommit();

      expect(move.defaultPrevented).toBe(false);
      expect(onLeft).not.toHaveBeenCalled();
      expect(node.style.transform).toBe("");
    },
  );

  it("settles and reattaches swipe listeners when animating flip is skipped (#1077)", async () => {
    await withIphoneRaf(async () => {
      const onLeft = vi.fn();
      renderHarness({ onLeft });
      const node = screen.getByTestId("swipe-target");
      setPageWidth(node);

      dispatchSteps(node, [
        ["touchstart", 300, 40, 1000],
        ["touchmove", 220, 42, 1000],
        ["touchmove", 20, 42, 2000],
      ]);
      await act(async () => {
        node.dispatchEvent(touch("touchend", 20, 42, node, 2000));
      });
      expect(onLeft).toHaveBeenCalledOnce();
      expect(gestureBusyGate.isBusy()).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 40);
      });
      expect(gestureBusyGate.isBusy()).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(CROSS_SLIDE_ARMED_SLACK_MS);
      });
      expect(gestureBusyGate.isBusy()).toBe(false);

      dispatchSteps(node, [
        ["touchstart", 300, 40, 3000],
        ["touchmove", 220, 42, 3000],
        ["touchmove", 20, 42, 4000],
      ]);
      await act(async () => {
        node.dispatchEvent(touch("touchend", 20, 42, node, 4000));
        await vi.advanceTimersByTimeAsync(
          SWIPE_PAGE_COMMIT_MS + 40 + CROSS_SLIDE_ARMED_SLACK_MS,
        );
      });
      expect(onLeft).toHaveBeenCalledTimes(2);
    });
  });

  it("holds the leaving pane until a swipe-back history traversal lands", async () => {
    history.replaceState({ ajaxPrevHash: "#/" }, "");
    const back = vi.spyOn(history, "back").mockImplementation(() => {});
    const leavingTarget = crossSlideLeavingTarget("right", PAGE_WIDTH);
    try {
      render(
        <PageCrossSlideProvider>
          <Harness onRight={() => navigateHashBack("#/")} />
          <LeavingPaneProbe />
        </PageCrossSlideProvider>,
      );
      const node = screen.getByTestId("swipe-target");
      setPageWidth(node);

      await act(async () => {
        dispatchSteps(node, [
          ["touchstart", 40, 40],
          ["touchmove", 160],
          ["touchmove", 200],
          ["touchend", 200],
        ]);
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(back).not.toHaveBeenCalled();
      expect(node.style.transform).toBe("translate3d(390px, 0px, 0px)");
      expect(node.style.transition).toContain("transform");
      expect(gestureBusyGate.isBusy()).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 40);
      });
      expect(back).toHaveBeenCalledOnce();
      const pane = screen.getByTestId("leaving-pane");
      expect(pane.style.transition).toContain("transform");
      expect(pane.style.transform).toBe(`translate3d(${leavingTarget}px, 0px, 0px)`);
      expect(gestureBusyGate.isBusy()).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 40);
      });
      expect(gestureBusyGate.isBusy()).toBe(true);
      expect(pane.style.transition).toContain("transform");

      await act(async () => {
        history.replaceState(null, "", "#/");
        window.dispatchEvent(new Event("hashchange"));
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(gestureBusyGate.isBusy()).toBe(false);
    } finally {
      back.mockRestore();
    }
  });

  it.each([
    [
      "mid-screen rightward",
      [
        ["touchstart", 200, 40, 1000],
        ["touchmove", 260, 42, 1000],
        ["touchmove", 100, 42, 1010],
        ["touchend", 100, 42, 1010],
      ],
    ],
    [
      "edge-armed rightward",
      [
        ["touchstart", 40, 40, 1000],
        ["touchmove", 60, 42, 1000],
        ["touchmove", 10, 42, 1010],
        ["touchend", 10, 42, 1010],
      ],
    ],
  ] as const)(
    "cancels %s swipe flicked back past its origin",
    async (_label, steps) => {
      const onRight = vi.fn();
      renderHarness({ onRight });
      const node = screen.getByTestId("swipe-target");
      setPageWidth(node);
      dispatchSteps(node, steps);
      await advanceCommit();
      expect(onRight).not.toHaveBeenCalled();
      expect(node.style.transform).toBe("");
    },
  );

  it("cancels the gesture when a second finger lands", async () => {
    const onLeft = vi.fn();
    renderHarness({ onLeft });
    const node = screen.getByTestId("swipe-target");
    setPageWidth(node);

    node.dispatchEvent(touch("touchstart", 200, 40, node, 1000));
    node.dispatchEvent(touch("touchmove", 120, 42, node, 1000));
    node.dispatchEvent(touch("touchstart", 150, 60, node, 1005, 2));
    dispatchSteps(node, [
      ["touchmove", 60, 42, 1010, 2],
      ["touchend", 60, 42, 1010],
    ]);
    await advanceCommit();
    expect(onLeft).not.toHaveBeenCalled();
    expect(node.style.transform).toBe("");
  });

  it("measures the edge zone from the root's left edge", async () => {
    renderHarness({});
    const node = screen.getByTestId("swipe-target");
    vi.spyOn(node, "getBoundingClientRect").mockReturnValue({ left: 100 } as DOMRect);

    node.dispatchEvent(touch("touchstart", 120, 40, node, 1000));
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 130, 42, node, 1000));
    });
    expect(node.style.transform).toBe("");
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 140, 42, node, 1000));
    });
    await nextFrame();
    expect(node.style.transform).toBe("translate3d(10px, 0px, 0px)");
  });

  it("does not edge-arm a touch that sits beyond the root's edge zone", async () => {
    renderHarness({});
    const node = screen.getByTestId("swipe-target");
    vi.spyOn(node, "getBoundingClientRect").mockReturnValue({ left: 100 } as DOMRect);

    node.dispatchEvent(touch("touchstart", 200, 40, node, 1000));
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 210, 42, node, 1000));
    });
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 220, 42, node, 1000));
    });
    expect(node.style.transform).toBe("");
  });

  it.each([
    ["textarea", (node: HTMLElement) => {
      const field = document.createElement("textarea");
      node.appendChild(field);
      return field;
    }, 1000, 1000],
    ["300ms hold", (node: HTMLElement) => node, 1000, 1300],
  ] as const)("needs full 48px edge engage on %s", async (_label, targetOf, start, move) => {
    renderHarness({});
    const node = screen.getByTestId("swipe-target");
    const target = targetOf(node);
    node.dispatchEvent(touch("touchstart", 40, 40, target, start));
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 50, 42, target, move));
      node.dispatchEvent(touch("touchmove", 80, 42, target, move));
    });
    expect(node.style.transform).toBe("");
    await act(async () => {
      node.dispatchEvent(touch("touchmove", 120, 42, target, move));
      node.dispatchEvent(touch("touchmove", 130, 42, target, move));
    });
    await nextFrame();
    expect(node.style.transform).toBe("translate3d(10px, 0px, 0px)");
  });

  it.each([
    {
      name: "edge touchstart no-move release",
      hash: taskHash("web/fix-login"),
      from_route: undefined as string | undefined,
      run: async (node: HTMLElement) => {
        expect(belowMounted()).toBe(false);
        await act(async () => {
          node.dispatchEvent(touch("touchstart", 40, 40, node));
        });
        expect(belowMounted()).toBe(true);
        await act(async () => {
          node.dispatchEvent(touch("touchend", 40, 40, node));
          await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
        });
        expect(belowMounted()).toBe(false);
      },
    },
    {
      name: "mid-screen right drag engages",
      hash: taskHash("web/fix-login"),
      from_route: undefined,
      run: async (node: HTMLElement) => {
        node.dispatchEvent(touch("touchstart", 200, 40, node));
        expect(belowMounted()).toBe(false);
        await act(async () => {
          node.dispatchEvent(touch("touchmove", 240, 42, node));
        });
        expect(belowMounted()).toBe(false);
        await act(async () => {
          node.dispatchEvent(touch("touchmove", 250, 42, node));
          node.dispatchEvent(touch("touchmove", 260, 42, node));
        });
        expect(belowMounted()).toBe(true);
      },
    },
    {
      name: "spring-back until settled",
      hash: taskHash("web/fix-login"),
      from_route: undefined,
      run: async (node: HTMLElement) => {
        setPageWidth(node);
        dispatchSteps(node, [
          ["touchstart", 40, 40, 1000],
          ["touchmove", 70, 42, 1000],
          ["touchmove", 120, 42, 2000],
        ]);
        await act(async () => {
          node.dispatchEvent(touch("touchend", 120, 42, node, 2000));
        });
        expect(belowMounted()).toBe(true);
        await advanceCommit();
        expect(belowMounted()).toBe(false);
      },
    },
    {
      name: "leftward drag never mounts",
      hash: taskHash("web/fix-login"),
      from_route: undefined,
      run: async (node: HTMLElement) => {
        node.dispatchEvent(touch("touchstart", 300, 40, node, 1000));
        await act(async () => {
          node.dispatchEvent(touch("touchmove", 250, 42, node, 1000));
          node.dispatchEvent(touch("touchmove", 120, 42, node, 2000));
        });
        expect(belowMounted()).toBe(false);
        await act(async () => {
          node.dispatchEvent(touch("touchend", 120, 42, node, 2000));
          await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
        });
        expect(belowMounted()).toBe(false);
      },
    },
    {
      name: "list route blocks edge touchstart (#1064)",
      hash: "#/",
      from_route: taskHash("web/fix-login"),
      run: async (node: HTMLElement) => {
        await act(async () => {
          node.dispatchEvent(touch("touchstart", 40, 40, node));
        });
        expect(belowMounted()).toBe(false);
        await act(async () => {
          dispatchSteps(node, [["touchmove", 120], ["touchend", 120]]);
          await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
        });
        expect(belowMounted()).toBe(false);
      },
    },
  ])("$name", async ({ hash, from_route, run }) => {
    window.location.hash = hash;
    renderWithBelowProbe({ onRight: vi.fn(), onLeft: vi.fn(), from_route });
    await run(screen.getByTestId("swipe-target"));
  });

  it("keeps the below layer mounted while a committed right cross-slide is active", async () => {
    await withIphoneRaf(async () => {
      const onRight = vi.fn();
      renderWithBelowProbe({ onRight });
      const node = screen.getByTestId("swipe-target");
      setPageWidth(node);
      await act(async () => {
        node.dispatchEvent(touch("touchstart", 40, 40, node, 0));
        node.dispatchEvent(touch("touchmove", 160, 42, node, 100));
        node.dispatchEvent(touch("touchmove", 200, 42, node, 200));
        node.dispatchEvent(touch("touchmove", 180, 42, node, 310));
        node.dispatchEvent(touch("touchmove", 196, 42, node, 370));
        node.dispatchEvent(touch("touchend", 196, 42, node, 400));
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(onRight).not.toHaveBeenCalled();
      expect(belowMounted()).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 40);
      });
      expect(onRight).toHaveBeenCalledOnce();
      expect(belowMounted()).toBe(true);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 40 + CROSS_SLIDE_ARMED_SLACK_MS);
      });
      expect(onRight).toHaveBeenCalledOnce();
      expect(belowMounted()).toBe(false);
    });
  });
});