import {
  createContext,
  createElement,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
  type RefObject,
  type TransitionEvent as ReactTransitionEvent,
} from "react";
import { flushSync } from "react-dom";
import {
  EDGE_ZONE_PX,
  RELEASE_VELOCITY_WINDOW_MS,
  crossSlideEnteringOffset,
  crossSlideLeavingTarget,
  crossSlideRemainingPx,
  isEdgeArmingExcludedTarget,
  navigateSwipeCommitOffset,
  navigateSwipeEnd,
  navigateSwipeMove,
  navigateSwipeStart,
  navigateSwipeTranslateX,
  releaseVelocity,
  type NavigateSwipeState,
} from "@/shared/gestures/navigateSwipe";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
import { parseRoute, type Route } from "@/shared/lib/routes";
import {
  type SwipeEnterDirection,
  afterPendingHistoryBack,
  setSwipeEnterDirection,
} from "@/shared/lib/swipeEnter";
import { captureSwipe, markNavigationStart } from "@/shared/lib/telemetry";
import { shouldSuppressPageSwipe } from "@/shared/lib/terminalSelecting";

export const SWIPE_PAGE_COMMIT_MS = 220;
export const SERIAL_SWIPE_COMMIT_BUDGET_MS = SWIPE_PAGE_COMMIT_MS * 2;
export const CROSS_SLIDE_ARMED_SLACK_MS = 80;
export const LIST_BACK_SETTLE_CAP_MS = 1000;
const SWIPE_COMMIT_MIN_MS = 80;
const SWIPE_COMMIT_VELOCITY_FLOOR = 0.45;
const EDGE_ARM_WINDOW_MS = 300;

export function computeSwipeCommitDurationMs(
  remainingPx: number,
  velocityPxPerMs: number,
  maxMs = SWIPE_PAGE_COMMIT_MS,
  minMs = SWIPE_COMMIT_MIN_MS,
): number {
  if (remainingPx <= 0) return 0;
  if (velocityPxPerMs > SWIPE_COMMIT_VELOCITY_FLOOR) {
    return Math.round(Math.max(minMs, Math.min(maxMs, remainingPx / velocityPxPerMs)));
  }
  return maxMs;
}

interface SwipePageTransitionOptions {
  onLeft?: () => void;
  onRight?: () => void;
  shouldIgnoreTarget?: (target: EventTarget | null) => boolean;
  capture?: boolean;
  from_route?: string;
  to_routeLeft?: string;
  to_routeRight?: string;
}

type SwipePageCommitDirection = "left" | "right";

interface SwipePageTransitionResult {
  dragX: number;
  swiping: boolean;
  style: CSSProperties;
  commit: (direction: SwipePageCommitDirection) => void;
}

type SwipeOutcome = {
  direction: "left" | "right";
  duration_ms: number;
  distance_px: number;
  completed: boolean;
  cancelled: boolean;
  release_velocity_px_per_ms: number;
  to_route?: string;
};

type CrossSlideCommitParams = {
  direction: SwipeEnterDirection;
  dragX: number;
  pageWidth: number;
  fromRoute: string;
  swipeOutcome: SwipeOutcome;
  navigate: () => void;
};

type ActiveCrossSlide = {
  leavingRoute: Route;
  direction: SwipeEnterDirection;
  leavingX: number;
  enteringX: number;
  commitMs: number;
  phase: "armed" | "animating";
  swipeOutcome: SwipeOutcome;
  fromRoute: string;
  pageWidth: number;
  settleStartedAt: number;
};

export type PageCrossSlideContextValue = {
  active: boolean;
  isBusy: () => boolean;
  leavingRoute: Route | null;
  beginCommit: (params: CrossSlideCommitParams) => boolean;
  paneStyle: (role: "leaving" | "entering") => CSSProperties;
  onEnteringTransitionEnd: (event: ReactTransitionEvent) => void;
  belowActive: boolean;
  showBelow: () => void;
  hideBelow: () => void;
  belowElRef: { current: HTMLElement | null };
};

const PageCrossSlideContext = createContext<PageCrossSlideContextValue | null>(null);

function swipeVelocity(distance_px: number, duration_ms: number): number {
  if (duration_ms <= 0) return 0;
  return Math.round((distance_px / duration_ms) * 1000) / 1000;
}

function isListRouteHash(hash: string): boolean {
  const kind = parseRoute(hash).kind;
  return kind === "dashboard" || kind === "project";
}

function isWorkspaceRouteHash(hash: string): boolean {
  const kind = parseRoute(hash).kind;
  return kind === "task" || kind === "session";
}

const BELOW_REST_OFFSET_RATIO = 0.3;
const BELOW_SCRIM_MAX_OPACITY = 0.1;

function belowLayerX(progress: number, width: number): number {
  const p = Math.max(0, Math.min(1, progress));
  return -BELOW_REST_OFFSET_RATIO * width + BELOW_REST_OFFSET_RATIO * width * p;
}

function writeBelowLayer(
  el: HTMLElement | null,
  progress: number,
  width: number,
  durationMs: number | null,
): void {
  if (!el) return;
  const p = Math.max(0, Math.min(1, progress));
  el.style.transition = durationMs === null ? "none" : `transform ${durationMs}ms var(--ease-spring)`;
  el.style.willChange = "transform";
  el.style.transform = `translate3d(${belowLayerX(p, width)}px, 0, 0)`;
  const scrim = el.querySelector<HTMLElement>(".page-stack-below-scrim");
  if (scrim) {
    scrim.style.transition = durationMs === null ? "none" : `opacity ${durationMs}ms var(--ease-spring)`;
    scrim.style.opacity = String(BELOW_SCRIM_MAX_OPACITY * (1 - p));
  }
}

function clearBelowLayer(el: HTMLElement | null): void {
  if (!el) return;
  el.style.transition = "";
  el.style.willChange = "";
  el.style.transform = "";
  const scrim = el.querySelector<HTMLElement>(".page-stack-below-scrim");
  if (scrim) {
    scrim.style.transition = "";
    scrim.style.opacity = "";
  }
}

function readTouch(event: TouchEvent): { x: number; y: number } | null {
  const touch = event.changedTouches[0] ?? event.touches[0];
  if (!touch) return null;
  return { x: touch.clientX, y: touch.clientY };
}

function eventTimeMs(event: Event): number {
  return event.timeStamp || performance.now();
}

export function scheduleCrossSlideAnimatingFlip(callback: () => void): void {
  const useTimeoutPath =
    typeof requestAnimationFrame !== "function" ||
    (typeof navigator !== "undefined" && /jsdom/i.test(navigator.userAgent));

  if (useTimeoutPath) {
    window.setTimeout(callback, 0);
    return;
  }

  requestAnimationFrame(() => {
    requestAnimationFrame(callback);
  });
}

export function PageCrossSlideProvider({ children }: { children: ReactNode }) {
  const [active, setActive] = useState<ActiveCrossSlide | null>(null);
  const [belowActive, setBelowActive] = useState(false);
  const belowElRef = useRef<HTMLElement | null>(null);
  const activeRef = useRef<ActiveCrossSlide | null>(null);
  activeRef.current = active;
  const settleHeldRef = useRef(false);
  const settleFallbackRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const listBackCapRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearSettleFallback = () => {
    if (settleFallbackRef.current !== null) {
      window.clearTimeout(settleFallbackRef.current);
      settleFallbackRef.current = null;
    }
  };

  const clearListBackCap = () => {
    if (listBackCapRef.current !== null) {
      window.clearTimeout(listBackCapRef.current);
      listBackCapRef.current = null;
    }
  };

  const releaseSettleGesture = () => {
    if (settleHeldRef.current) {
      settleHeldRef.current = false;
      gestureBusyGate.end();
    }
  };

  const holdSettleGesture = () => {
    if (!settleHeldRef.current) {
      settleHeldRef.current = true;
      gestureBusyGate.begin();
    }
  };

  const finishCrossSlide = useCallback(() => {
    clearSettleFallback();
    clearListBackCap();
    const slide = activeRef.current;
    if (!slide) return;
    const settle_ms = Math.round(performance.now() - slide.settleStartedAt);
    captureSwipe({
      direction: slide.swipeOutcome.direction,
      duration_ms: slide.swipeOutcome.duration_ms,
      distance_px: slide.swipeOutcome.distance_px,
      page_width_px: slide.pageWidth,
      velocity_px_per_ms: swipeVelocity(
        slide.swipeOutcome.distance_px,
        slide.swipeOutcome.duration_ms,
      ),
      completed: slide.swipeOutcome.completed,
      cancelled: slide.swipeOutcome.cancelled,
      settle_ms,
      from_route: slide.fromRoute,
      ...(slide.swipeOutcome.to_route ? { to_route: slide.swipeOutcome.to_route } : {}),
    });
    clearBelowLayer(belowElRef.current);
    activeRef.current = null;
    setActive(null);
    setBelowActive(false);
    releaseSettleGesture();
  }, []);

  const beginCommit = useCallback((params: CrossSlideCommitParams) => {
    if (activeRef.current) return false;
    const leavingRoute = parseRoute(window.location.hash);
    const remaining = crossSlideRemainingPx(
      params.direction,
      params.dragX,
      params.pageWidth,
    );
    const commitMs = computeSwipeCommitDurationMs(
      remaining,
      Math.abs(params.swipeOutcome.release_velocity_px_per_ms),
    );
    holdSettleGesture();
    const nextActive: ActiveCrossSlide = {
      leavingRoute,
      direction: params.direction,
      leavingX: params.dragX,
      enteringX: crossSlideEnteringOffset(params.direction, params.dragX, params.pageWidth),
      commitMs,
      phase: "armed",
      swipeOutcome: params.swipeOutcome,
      fromRoute: params.fromRoute,
      pageWidth: params.pageWidth,
      settleStartedAt: performance.now(),
    };
    const scheduleSettleFallback = (delayMs: number) => {
      clearSettleFallback();
      settleFallbackRef.current = window.setTimeout(() => {
        settleFallbackRef.current = null;
        finishCrossSlide();
      }, delayMs);
    };

    const flipToAnimating = (scheduleSettle: boolean) => {
      if (activeRef.current !== nextActive) return;
      if (nextActive.direction === "right" && belowElRef.current) {
        writeBelowLayer(belowElRef.current, params.dragX / params.pageWidth, params.pageWidth, null);
        belowElRef.current.getBoundingClientRect();
        writeBelowLayer(belowElRef.current, 1, params.pageWidth, commitMs);
      }
      setActive((current) => {
        if (!current || current.phase !== "armed") return current;
        const animating = {
          ...current,
          phase: "animating" as const,
          leavingX: crossSlideLeavingTarget(current.direction, current.pageWidth),
          enteringX: 0,
        };
        activeRef.current = animating;
        return animating;
      });
      if (scheduleSettle) scheduleSettleFallback(commitMs + 40);
    };

    const scheduleListBackSettle = () => {
      const releaseAt = performance.now();
      let hashLanded = false;

      const scheduleFinishAfterMinDuration = () => {
        const elapsed = performance.now() - releaseAt;
        const delay = Math.max(0, commitMs + 40 - elapsed);
        scheduleSettleFallback(delay);
      };

      afterPendingHistoryBack(() => {
        hashLanded = true;
        scheduleFinishAfterMinDuration();
      });

      window.setTimeout(() => {
        if (hashLanded) scheduleFinishAfterMinDuration();
      }, commitMs + 40);

      clearListBackCap();
      listBackCapRef.current = window.setTimeout(() => {
        listBackCapRef.current = null;
        finishCrossSlide();
      }, LIST_BACK_SETTLE_CAP_MS);
    };

    const listBackRelease =
      params.direction === "right" &&
      params.dragX !== 0 &&
      (leavingRoute.kind === "task" || leavingRoute.kind === "session");

    if (listBackRelease) {
      flushSync(() => {
        activeRef.current = nextActive;
        setActive(nextActive);
        setBelowActive(true);
      });
      document.documentElement.getBoundingClientRect();
      flushSync(() => {
        flipToAnimating(false);
      });
    } else {
      activeRef.current = nextActive;
      setActive(nextActive);
      setBelowActive(params.direction === "right");
      scheduleSettleFallback(commitMs + 40 + CROSS_SLIDE_ARMED_SLACK_MS);
    }

    markNavigationStart(params.fromRoute, "swipe");
    params.navigate();

    if (listBackRelease) {
      scheduleListBackSettle();
    } else {
      afterPendingHistoryBack(() => scheduleCrossSlideAnimatingFlip(() => flipToAnimating(true)));
    }
    return true;
  }, [finishCrossSlide]);

  const paneStyle = useCallback(
    (role: "leaving" | "entering"): CSSProperties => {
      if (!active) return {};
      const x = role === "leaving" ? active.leavingX : active.enteringX;
      return {
        transform: `translate3d(${x}px, 0, 0)`,
        transition:
          active.phase === "animating"
            ? `transform ${active.commitMs}ms var(--ease-spring)`
            : "none",
      };
    },
    [active],
  );

  const onEnteringTransitionEnd = useCallback(
    (event: ReactTransitionEvent) => {
      if (!activeRef.current || event.propertyName !== "transform") return;
      if (event.target !== event.currentTarget) return;
      finishCrossSlide();
    },
    [finishCrossSlide],
  );

  const isBusy = useCallback(() => activeRef.current !== null, []);

  const showBelow = useCallback(() => {
    setBelowActive(true);
  }, []);

  const hideBelow = useCallback(() => {
    if (activeRef.current !== null) return;
    setBelowActive(false);
  }, []);

  const value: PageCrossSlideContextValue = {
    active: active !== null,
    isBusy,
    leavingRoute: active?.leavingRoute ?? null,
    beginCommit,
    paneStyle,
    onEnteringTransitionEnd,
    belowActive,
    showBelow,
    hideBelow,
    belowElRef,
  };

  return createElement(PageCrossSlideContext.Provider, { value }, children);
}

function usePageCrossSlide(): PageCrossSlideContextValue | null {
  return useContext(PageCrossSlideContext);
}

export { usePageCrossSlide };

export function useSwipePageTransition(
  ref: RefObject<HTMLElement | null>,
  options: SwipePageTransitionOptions,
): SwipePageTransitionResult {
  const crossSlide = usePageCrossSlide();
  const crossSlideRef = useRef(crossSlide);
  crossSlideRef.current = crossSlide;
  const optsRef = useRef(options);
  optsRef.current = options;
  const swipeRef = useRef<NavigateSwipeState>(navigateSwipeStart());
  const originRef = useRef({ x: 0, y: 0 });
  const touchStartedAtRef = useRef(0);
  const samplesRef = useRef<Array<{ t: number; x: number }>>([]);
  const touchTargetRef = useRef<EventTarget | null>(null);
  const maxDistanceRef = useRef(0);
  const [dragX, setDragX] = useState(0);
  const [dragging, setDragging] = useState(false);
  const [settling, setSettling] = useState(false);
  const settlingRef = useRef(false);
  const dragGestureHeldRef = useRef(false);
  const settleGestureHeldRef = useRef(false);
  const commitRef = useRef<(direction: SwipePageCommitDirection) => void>(() => {});

  const settleDurationRef = useRef(SWIPE_PAGE_COMMIT_MS);

  const holdDragGesture = () => {
    if (!dragGestureHeldRef.current) {
      dragGestureHeldRef.current = true;
      gestureBusyGate.begin();
    }
  };

  const releaseDragGesture = () => {
    if (dragGestureHeldRef.current) {
      dragGestureHeldRef.current = false;
      gestureBusyGate.end();
    }
  };

  const holdSettleGesture = () => {
    if (!settleGestureHeldRef.current) {
      settleGestureHeldRef.current = true;
      gestureBusyGate.begin();
    }
  };

  const releaseSettleGesture = () => {
    if (settleGestureHeldRef.current) {
      settleGestureHeldRef.current = false;
      gestureBusyGate.end();
    }
  };

  const releaseGestures = () => {
    releaseDragGesture();
    releaseSettleGesture();
  };

  useEffect(() => {
    if (crossSlide?.active) return;
    const root = ref.current;
    if (!root) return;

    const capture = options.capture ?? true;

    const pageWidth = () => root.clientWidth || window.innerWidth;

    const readFromRoute = () =>
      optsRef.current.from_route ?? window.location.hash;

    const capRightCommit = () => {
      const current = window.location.hash;
      if (!isListRouteHash(current)) return false;
      const origin = optsRef.current.from_route ?? current;
      return !isListRouteHash(origin);
    };

    let trackFrame: number | null = null;
    const fingerX = () => navigateSwipeTranslateX(swipeRef.current);
    const trackTransform = (x: number) => (x ? `translate3d(${x}px, 0, 0)` : "");

    const cancelTrackFrame = () => {
      if (trackFrame !== null) {
        cancelAnimationFrame(trackFrame);
        trackFrame = null;
      }
    };

    const writeTrack = () => {
      trackFrame = null;
      const x = fingerX();
      root.style.transition = "none";
      root.style.transform = trackTransform(x);
      writeBelowLayer(
        crossSlideRef.current?.belowElRef.current ?? null,
        x / pageWidth(),
        pageWidth(),
        null,
      );
    };

    const pinAndSettle = (targetX: number, durationMs: number) => {
      cancelTrackFrame();
      const x = fingerX();
      root.style.transition = "none";
      root.style.transform = trackTransform(x);
      root.getBoundingClientRect();
      root.style.transition = `transform ${durationMs}ms var(--ease-spring)`;
      root.style.transform = trackTransform(targetX);
      writeBelowLayer(
        crossSlideRef.current?.belowElRef.current ?? null,
        targetX / pageWidth(),
        pageWidth(),
        durationMs,
      );
    };

    const reset = () => {
      swipeRef.current = navigateSwipeStart();
      touchTargetRef.current = null;
      settlingRef.current = false;
      maxDistanceRef.current = 0;
      releaseGestures();
      cancelTrackFrame();
      root.style.transform = "";
      root.style.transition = "";
      if (!crossSlideRef.current?.isBusy()) {
        clearBelowLayer(crossSlideRef.current?.belowElRef.current ?? null);
      }
      crossSlideRef.current?.hideBelow();
      setDragX(0);
      setDragging(false);
      setSettling(false);
    };

    let settleTimer: ReturnType<typeof setTimeout> | null = null;
    let settleOnTransitionEnd: ((event: TransitionEvent) => void) | null = null;
    let settleAborted = false;

    const clearSettle = () => {
      if (settleOnTransitionEnd) {
        root.removeEventListener("transitionend", settleOnTransitionEnd);
        settleOnTransitionEnd = null;
      }
      if (settleTimer !== null) {
        window.clearTimeout(settleTimer);
        settleTimer = null;
      }
    };

    const abortSettle = () => {
      settleAborted = true;
      clearSettle();
    };

    const tryCrossSlideCommit = (
      direction: SwipeEnterDirection,
      swipeOutcome: SwipeOutcome,
      navigate: () => void,
      dragX = swipeRef.current.engaged ? navigateSwipeTranslateX(swipeRef.current) : 0,
    ): boolean => {
      const controller = crossSlideRef.current;
      if (!controller || controller.isBusy()) return false;
      return controller.beginCommit({
        direction,
        dragX,
        pageWidth: pageWidth(),
        fromRoute: readFromRoute(),
        swipeOutcome,
        navigate,
      });
    };

    const animateTo = (
      targetX: number,
      direction: SwipeEnterDirection | null,
      swipeOutcome: SwipeOutcome | null,
      then?: () => void,
      commitDurationMs = SWIPE_PAGE_COMMIT_MS,
    ) => {
      if (settlingRef.current) return;
      const listBack =
        direction === "right" &&
        swipeRef.current.engaged &&
        isWorkspaceRouteHash(window.location.hash);
      if (direction && then && swipeOutcome && !listBack) {
        if (tryCrossSlideCommit(direction, swipeOutcome, then)) {
          reset();
          return;
        }
        if (crossSlideRef.current?.isBusy()) return;
      }
      settlingRef.current = true;
      settleDurationRef.current = commitDurationMs;
      settleAborted = false;
      pinAndSettle(targetX, commitDurationMs);
      releaseDragGesture();
      holdSettleGesture();
      setDragging(false);
      setSettling(true);
      setDragX(targetX);
      const settleStartedAt = performance.now();
      const fromRouteAtCommit = readFromRoute();

      let finished = false;
      const finish = () => {
        if (finished || settleAborted) return;
        finished = true;
        clearSettle();
        if (listBack && direction && then && swipeOutcome) {
          if (tryCrossSlideCommit(direction, swipeOutcome, then, targetX)) {
            reset();
            return;
          }
        }
        const settle_ms = Math.round(performance.now() - settleStartedAt);
        if (swipeOutcome) {
          const page_width_px = pageWidth();
          captureSwipe({
            direction: swipeOutcome.direction,
            duration_ms: swipeOutcome.duration_ms,
            distance_px: swipeOutcome.distance_px,
            page_width_px,
            velocity_px_per_ms: swipeVelocity(
              swipeOutcome.distance_px,
              swipeOutcome.duration_ms,
            ),
            completed: swipeOutcome.completed,
            cancelled: swipeOutcome.cancelled,
            settle_ms,
            from_route: fromRouteAtCommit,
            ...(swipeOutcome.to_route ? { to_route: swipeOutcome.to_route } : {}),
          });
        }
        if (direction) setSwipeEnterDirection(direction);
        if (then) {
          const toRoute = swipeOutcome?.to_route;
          if (toRoute !== undefined && toRoute === window.location.hash) {
            reset();
            return;
          }
          markNavigationStart(fromRouteAtCommit, "swipe");
          releaseSettleGesture();
          then();
        } else {
          reset();
        }
      };

      const onTransitionEnd = (event: TransitionEvent) => {
        if (event.target !== root || event.propertyName !== "transform") return;
        finish();
      };

      settleTimer = window.setTimeout(finish, commitDurationMs + 40);
      settleOnTransitionEnd = onTransitionEnd;
      root.addEventListener("transitionend", onTransitionEnd);
    };

    commitRef.current = (direction: SwipePageCommitDirection) => {
      if (direction === "right" && capRightCommit()) return;
      const width = pageWidth();
      const swipeOutcome: SwipeOutcome = {
        direction,
        duration_ms: 0,
        distance_px: width,
        completed: true,
        cancelled: false,
        release_velocity_px_per_ms: 0,
        to_route:
          direction === "left"
            ? optsRef.current.to_routeLeft
            : optsRef.current.to_routeRight,
      };
      if (direction === "left" && optsRef.current.onLeft) {
        animateTo(
          navigateSwipeCommitOffset("left", width),
          "left",
          swipeOutcome,
          () => optsRef.current.onLeft?.(),
        );
        return;
      }
      if (direction === "right" && optsRef.current.onRight) {
        animateTo(
          navigateSwipeCommitOffset("right", width),
          "right",
          swipeOutcome,
          () => optsRef.current.onRight?.(),
        );
      }
    };

    const onTouchStart = (event: TouchEvent) => {
      if (event.touches.length > 1) {
        reset();
        return;
      }
      if (optsRef.current.shouldIgnoreTarget?.(event.target)) {
        touchTargetRef.current = null;
        return;
      }
      if (shouldSuppressPageSwipe(event.target)) {
        touchTargetRef.current = null;
        return;
      }
      const point = readTouch(event);
      if (!point) return;
      const startedAt = eventTimeMs(event);
      const rootLeft = root.getBoundingClientRect().left;
      touchTargetRef.current = event.target;
      originRef.current = point;
      touchStartedAtRef.current = startedAt;
      maxDistanceRef.current = 0;
      const edgeStart =
        point.x - rootLeft <= EDGE_ZONE_PX && !isEdgeArmingExcludedTarget(event.target);
      swipeRef.current = navigateSwipeStart(edgeStart);
      if (edgeStart && optsRef.current.onRight && !capRightCommit()) {
        crossSlideRef.current?.showBelow();
      }
      samplesRef.current = [{ t: startedAt, x: point.x }];
      setDragging(false);
      setSettling(false);
      setDragX(0);
    };

    const onTouchMove = (event: TouchEvent) => {
      if (!touchTargetRef.current) return;
      if (event.touches.length > 1) {
        reset();
        return;
      }
      const target = event.target ?? touchTargetRef.current;
      if (
        shouldSuppressPageSwipe(target) ||
        optsRef.current.shouldIgnoreTarget?.(target)
      ) {
        reset();
        return;
      }
      const point = readTouch(event);
      if (!point) return;
      const now = eventTimeMs(event);
      const samples = samplesRef.current;
      while (samples.length > 0 && samples[0].t < now - RELEASE_VELOCITY_WINDOW_MS) {
        samples.shift();
      }
      samples.push({ t: now, x: point.x });
      if (swipeRef.current.edgeStart && now - touchStartedAtRef.current >= EDGE_ARM_WINDOW_MS) {
        swipeRef.current = { ...swipeRef.current, edgeStart: false };
      }
      const dx = point.x - originRef.current.x;
      const dy = point.y - originRef.current.y;
      const next = navigateSwipeMove(swipeRef.current, dx, dy, pageWidth(), {
        capRightCommit: capRightCommit(),
        blockLeft: !optsRef.current.onLeft,
      });
      swipeRef.current = next;
      if (
        next.engaged &&
        navigateSwipeTranslateX(next) > 0 &&
        optsRef.current.onRight
      ) {
        crossSlideRef.current?.showBelow();
      }
      if (!next.engaged) return;
      if (event.cancelable) event.preventDefault();
      const distance = Math.abs(navigateSwipeTranslateX(next));
      if (distance > maxDistanceRef.current) {
        maxDistanceRef.current = distance;
      }
      if (!dragGestureHeldRef.current) {
        holdDragGesture();
        setDragging(true);
        setSettling(false);
      }
      if (trackFrame === null) trackFrame = requestAnimationFrame(writeTrack);
    };

    const onTouchEnd = (event: TouchEvent) => {
      if (!touchTargetRef.current) return;
      if (
        shouldSuppressPageSwipe(touchTargetRef.current) ||
        optsRef.current.shouldIgnoreTarget?.(touchTargetRef.current)
      ) {
        reset();
        return;
      }
      const width = pageWidth();
      const endedAt = eventTimeMs(event);
      const v = releaseVelocity(samplesRef.current, endedAt);
      const direction = navigateSwipeEnd(swipeRef.current, {
        capRightCommit: capRightCommit(),
        pageWidth: width,
        releaseVelocity: v,
      });
      const duration_ms = Math.round(endedAt - touchStartedAtRef.current);
      const distance_px = Math.round(maxDistanceRef.current);
      const dragX = swipeRef.current.engaged
        ? navigateSwipeTranslateX(swipeRef.current)
        : 0;
      const cancelDurationMs = computeSwipeCommitDurationMs(
        Math.abs(dragX),
        Math.abs(v),
      );

      if (direction === "left" && optsRef.current.onLeft) {
        animateTo(
          navigateSwipeCommitOffset("left", width),
          "left",
          {
            direction: "left",
            duration_ms,
            distance_px,
            completed: true,
            cancelled: false,
            release_velocity_px_per_ms: v,
            to_route: optsRef.current.to_routeLeft,
          },
          () => optsRef.current.onLeft?.(),
        );
        return;
      }
      if (direction === "right" && optsRef.current.onRight) {
        animateTo(
          navigateSwipeCommitOffset("right", width),
          "right",
          {
            direction: "right",
            duration_ms,
            distance_px,
            completed: true,
            cancelled: false,
            release_velocity_px_per_ms: v,
            to_route: optsRef.current.to_routeRight,
          },
          () => optsRef.current.onRight?.(),
          computeSwipeCommitDurationMs(width - dragX, Math.abs(v)),
        );
        return;
      }

      if (swipeRef.current.engaged) {
        const snapDirection: "left" | "right" =
          navigateSwipeTranslateX(swipeRef.current) < 0 ? "left" : "right";
        animateTo(
          0,
          null,
          {
            direction: snapDirection,
            duration_ms,
            distance_px,
            completed: false,
            cancelled: true,
            release_velocity_px_per_ms: v,
          },
          undefined,
          cancelDurationMs,
        );
        return;
      }
      reset();
    };

    root.addEventListener("touchstart", onTouchStart, { capture, passive: true });
    root.addEventListener("touchmove", onTouchMove, { capture, passive: false });
    root.addEventListener("touchend", onTouchEnd, { capture, passive: true });
    root.addEventListener("touchcancel", reset, { capture, passive: true });

    return () => {
      abortSettle();
      cancelTrackFrame();
      releaseGestures();
      crossSlideRef.current?.hideBelow();
      root.removeEventListener("touchstart", onTouchStart, capture);
      root.removeEventListener("touchmove", onTouchMove, capture);
      root.removeEventListener("touchend", onTouchEnd, capture);
      root.removeEventListener("touchcancel", reset, capture);
    };
  }, [crossSlide?.active, options.capture, ref]);

  const commit = useCallback((direction: SwipePageCommitDirection) => {
    commitRef.current(direction);
  }, []);

  if (crossSlide?.active) {
    return { dragX: 0, swiping: false, style: {}, commit };
  }

  const swiping = dragging || settling;
  const style: CSSProperties = {
    transform: dragX ? `translate3d(${dragX}px, 0, 0)` : undefined,
    transition: dragging
      ? "none"
      : settling
        ? `transform ${settleDurationRef.current}ms var(--ease-spring)`
        : undefined,
  };

  return { dragX, swiping, style, commit };
}
