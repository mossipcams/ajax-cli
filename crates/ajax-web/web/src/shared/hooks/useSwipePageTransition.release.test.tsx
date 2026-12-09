import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, act } from "@testing-library/react";
import {
  PageCrossSlideProvider,
  usePageCrossSlide,
  LIST_BACK_SETTLE_CAP_MS,
  type PageCrossSlideContextValue,
} from "./useSwipePageTransition";
import { crossSlideLeavingTarget } from "@/shared/gestures/navigateSwipe";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
import { sessionHash, taskDiffHash, taskHash } from "@/shared/lib/routes";
import { navigateHashBack } from "@/shared/lib/swipeEnter";

type BeginCommit = PageCrossSlideContextValue["beginCommit"];
type CommitParams = Parameters<BeginCommit>[0];

function ReleaseProbe({
  beginCommitRef,
}: {
  beginCommitRef: { current: BeginCommit | null };
}) {
  const crossSlide = usePageCrossSlide();
  if (beginCommitRef) beginCommitRef.current = crossSlide?.beginCommit ?? null;
  return <div data-testid="leaving-pane" style={crossSlide?.paneStyle("leaving")} />;
}

function swipeOutcome() {
  return {
    direction: "right" as const,
    duration_ms: 120,
    distance_px: 200,
    completed: true,
    cancelled: false,
    release_velocity_px_per_ms: 0.8,
    to_route: "#/",
  };
}

function commitParams(
  pageWidth: number,
  dragX: number,
  navigate: () => void,
  fromRoute: string,
): CommitParams {
  return {
    direction: "right",
    dragX,
    pageWidth,
    fromRoute,
    swipeOutcome: swipeOutcome(),
    navigate,
  };
}

describe("useSwipePageTransition release (#1763)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    while (gestureBusyGate.isBusy()) gestureBusyGate.end();
  });

  afterEach(() => {
    vi.useRealTimers();
    window.location.hash = "";
  });

  it.each([
    ["task", taskHash("web/fix-login")],
    ["session", sessionHash("web/fix-login")],
  ])(
    "starts the leaving pane animating immediately on %s back without hashchange",
    (_label, hash) => {
      window.location.hash = hash;
      const navigate = vi.fn();
      const beginCommitRef: { current: BeginCommit | null } = { current: null };
      const pageWidth = 390;
      const dragX = 200;
      const leavingTarget = crossSlideLeavingTarget("right", pageWidth);

      render(
        <PageCrossSlideProvider>
          <ReleaseProbe beginCommitRef={beginCommitRef} />
        </PageCrossSlideProvider>,
      );

      act(() => {
        beginCommitRef.current!(commitParams(pageWidth, dragX, navigate, hash));
      });

      const pane = screen.getByTestId("leaving-pane");
      expect(pane.style.transition).toContain("transform");
      expect(pane.style.transform).toBe(`translate3d(${leavingTarget}px, 0px, 0px)`);
      expect(navigate).toHaveBeenCalledOnce();
    },
  );

  it("does not advance to animating before hashchange on workspace-to-workspace back", () => {
    window.location.hash = taskDiffHash("web/fix-login");
    history.replaceState({ ajaxPrevHash: taskHash("web/fix-login") }, "");
    const back = vi.spyOn(history, "back").mockImplementation(() => {});
    const beginCommitRef: { current: BeginCommit | null } = { current: null };
    const pageWidth = 390;
    const dragX = 200;

    try {
      render(
        <PageCrossSlideProvider>
          <ReleaseProbe beginCommitRef={beginCommitRef} />
        </PageCrossSlideProvider>,
      );

      act(() => {
        beginCommitRef.current!(
          commitParams(pageWidth, dragX, back as unknown as () => void, window.location.hash),
        );
      });

      const pane = screen.getByTestId("leaving-pane");
      expect(pane.style.transition).toBe("none");
      expect(pane.style.transform).toBe(`translate3d(${dragX}px, 0px, 0px)`);
      expect(back).toHaveBeenCalledOnce();
    } finally {
      back.mockRestore();
    }
  });

  it("does not finish via settle fallback before animating on list back", () => {
    window.location.hash = taskHash("web/fix-login");
    const navigate = vi.fn();
    const beginCommitRef: { current: BeginCommit | null } = { current: null };
    const pageWidth = 390;

    render(
      <PageCrossSlideProvider>
        <ReleaseProbe beginCommitRef={beginCommitRef} />
      </PageCrossSlideProvider>,
    );

    act(() => {
      beginCommitRef.current!(
        commitParams(pageWidth, 200, navigate, window.location.hash),
      );
    });

    const pane = screen.getByTestId("leaving-pane");
    expect(pane.style.transition).toContain("transform");
    expect(gestureBusyGate.isBusy()).toBe(true);
    expect(pane.style.transform).toMatch(/^translate3d\(\d+px, 0px, 0px\)$/);
    expect(pane.style.transform).not.toBe("translate3d(200px, 0px, 0px)");
  });

  it("finishes via hard cap when hashchange never lands", async () => {
    window.location.hash = taskHash("web/fix-login");
    history.replaceState({ ajaxPrevHash: "#/" }, "");
    const back = vi.spyOn(history, "back").mockImplementation(() => {});
    const beginCommitRef: { current: BeginCommit | null } = { current: null };
    const pageWidth = 390;

    try {
      render(
        <PageCrossSlideProvider>
          <ReleaseProbe beginCommitRef={beginCommitRef} />
        </PageCrossSlideProvider>,
      );

      act(() => {
        beginCommitRef.current!(
          commitParams(pageWidth, 200, () => navigateHashBack("#/"), window.location.hash),
        );
      });

      expect(gestureBusyGate.isBusy()).toBe(true);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(LIST_BACK_SETTLE_CAP_MS);
      });

      expect(gestureBusyGate.isBusy()).toBe(false);
    } finally {
      back.mockRestore();
    }
  });

  it("ignores bubbled transitionend from descendants (#1794)", () => {
    window.location.hash = taskHash("web/fix-login");
    const beginCommitRef: { current: BeginCommit | null } = { current: null };
    const crossSlideRef: { current: PageCrossSlideContextValue | null } = { current: null };
    const pageWidth = 390;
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
      beginCommitRef.current!(commitParams(pageWidth, dragX, vi.fn(), window.location.hash));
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
