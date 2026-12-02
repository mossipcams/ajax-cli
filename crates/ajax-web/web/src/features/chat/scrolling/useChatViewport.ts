import { useEffect, useRef, type RefObject } from "react";
import {
  afterTranscriptLayoutSettles,
  captureTranscriptGeometry,
  claimSessionViewportOwnership,
  pinTranscriptToLiveEdge,
  releaseSessionViewportOwnership,
  restoreTranscriptGeometry,
  sessionSurfaceStyle,
  type TranscriptGeometry,
} from "@/shared/lib/sessionViewport";
import { useMobileKeyboard } from "@/shared/hooks/useMobileKeyboard";

interface Options {
  threadRef: RefObject<HTMLDivElement | null>;
  composerRef: RefObject<HTMLTextAreaElement | null>;
  pinnedRef: RefObject<boolean>;
  ignoreScrollIntentRef: RefObject<boolean>;
  layoutTransitionRef: RefObject<boolean>;
  onRestoreLiveEdge?: () => void;
}

export function useChatViewport({
  threadRef,
  composerRef,
  pinnedRef,
  ignoreScrollIntentRef,
  layoutTransitionRef,
  onRestoreLiveEdge,
}: Options) {
  const { keyboardOpen, keyboardHeight, innerHeight, visualViewportHeight } = useMobileKeyboard();
  const geometryRef = useRef<TranscriptGeometry | null>(null);
  const preKeyboardGeometryRef = useRef<TranscriptGeometry | null>(null);
  const keyboardOpenRef = useRef(keyboardOpen);
  const userGestureActiveRef = useRef(false);
  const momentumUntilRef = useRef(0);
  const keyboardTransitionInitRef = useRef(true);
  const prevKeyboardOpenRef = useRef<boolean | null>(null);
  const composerHeightRef = useRef(0);

  keyboardOpenRef.current = keyboardOpen;

  useEffect(() => {
    claimSessionViewportOwnership();
    return () => releaseSessionViewportOwnership();
  }, []);

  useEffect(() => {
    const node = threadRef.current;
    if (!node) return;

    geometryRef.current = captureTranscriptGeometry(node);
    const MOMENTUM_MS = 300;
    let wheelScrollPending = false;

    const isMomentumActive = () => Date.now() < momentumUntilRef.current;
    const extendMomentum = () => {
      momentumUntilRef.current = Date.now() + MOMENTUM_MS;
    };

    const onScroll = () => {
      const geometry = captureTranscriptGeometry(node);
      if (keyboardOpenRef.current && !ignoreScrollIntentRef.current) {
        const gestureActive = userGestureActiveRef.current || wheelScrollPending;
        const userDriven = gestureActive || isMomentumActive();
        if (userDriven) {
          preKeyboardGeometryRef.current = geometry;
          extendMomentum();
        }
      }
      wheelScrollPending = false;
      if (ignoreScrollIntentRef.current) return;
      geometryRef.current = geometry;
    };

    const onTouchStart = () => {
      userGestureActiveRef.current = true;
    };
    const onTouchEnd = () => {
      userGestureActiveRef.current = false;
    };
    const onPointerDown = (event: PointerEvent) => {
      if (event.isPrimary && event.pointerType !== "touch") {
        userGestureActiveRef.current = true;
      }
    };
    const onPointerEnd = (event: PointerEvent) => {
      if (event.isPrimary && event.pointerType !== "touch") {
        userGestureActiveRef.current = false;
      }
    };
    const onWheel = () => {
      wheelScrollPending = true;
    };

    const passive = { passive: true } as const;
    node.addEventListener("scroll", onScroll, passive);
    node.addEventListener("touchstart", onTouchStart, passive);
    node.addEventListener("touchend", onTouchEnd, passive);
    node.addEventListener("touchcancel", onTouchEnd, passive);
    node.addEventListener("pointerdown", onPointerDown, passive);
    node.addEventListener("wheel", onWheel, passive);
    window.addEventListener("pointerup", onPointerEnd, passive);
    window.addEventListener("pointercancel", onPointerEnd, passive);
    return () => {
      node.removeEventListener("scroll", onScroll);
      node.removeEventListener("touchstart", onTouchStart);
      node.removeEventListener("touchend", onTouchEnd);
      node.removeEventListener("touchcancel", onTouchEnd);
      node.removeEventListener("pointerdown", onPointerDown);
      node.removeEventListener("wheel", onWheel);
      window.removeEventListener("pointerup", onPointerEnd);
      window.removeEventListener("pointercancel", onPointerEnd);
      userGestureActiveRef.current = false;
      momentumUntilRef.current = 0;
    };
  }, [threadRef, ignoreScrollIntentRef]);

  useEffect(() => {
    const node = threadRef.current;
    if (!node) return;

    if (keyboardTransitionInitRef.current) {
      keyboardTransitionInitRef.current = false;
      prevKeyboardOpenRef.current = keyboardOpen;
      geometryRef.current = captureTranscriptGeometry(node);
      return;
    }

    if (prevKeyboardOpenRef.current === keyboardOpen) return;

    const opening = prevKeyboardOpenRef.current === false && keyboardOpen;
    const closing = prevKeyboardOpenRef.current === true && !keyboardOpen;

    if (opening) {
      preKeyboardGeometryRef.current =
        geometryRef.current ?? captureTranscriptGeometry(node);
      momentumUntilRef.current = 0;
    }

    const before =
      closing && preKeyboardGeometryRef.current
        ? preKeyboardGeometryRef.current
        : geometryRef.current ?? captureTranscriptGeometry(node);
    const restoreTarget: TranscriptGeometry = {
      ...before,
      atBottom: before.atBottom,
    };

    prevKeyboardOpenRef.current = keyboardOpen;
    layoutTransitionRef.current = true;
    ignoreScrollIntentRef.current = true;

    const cancelSettle = afterTranscriptLayoutSettles(
      node,
      restoreTarget,
      () => {
        restoreTranscriptGeometry(node, restoreTarget);
        if (closing && restoreTarget.atBottom) onRestoreLiveEdge?.();
        geometryRef.current = captureTranscriptGeometry(node);
        ignoreScrollIntentRef.current = false;
        layoutTransitionRef.current = false;
        if (closing) {
          preKeyboardGeometryRef.current = null;
          momentumUntilRef.current = 0;
        }
      },
      { ignoreProgrammaticScroll: ignoreScrollIntentRef, pinnedRef },
    );

    return () => {
      cancelSettle();
      ignoreScrollIntentRef.current = false;
      layoutTransitionRef.current = false;
    };
  }, [
    keyboardOpen,
    ignoreScrollIntentRef,
    layoutTransitionRef,
    onRestoreLiveEdge,
    threadRef,
  ]);

  useEffect(() => {
    const composer = composerRef.current;
    const node = threadRef.current;
    if (!composer || !node || typeof ResizeObserver === "undefined") return;

    composerHeightRef.current = composer.offsetHeight;
    const observer = new ResizeObserver(() => {
      const nextHeight = composer.offsetHeight;
      if (nextHeight === composerHeightRef.current) return;
      composerHeightRef.current = nextHeight;

      if (!pinnedRef.current) return;

      ignoreScrollIntentRef.current = true;
      pinTranscriptToLiveEdge(node);
      geometryRef.current = captureTranscriptGeometry(node);
      ignoreScrollIntentRef.current = false;
    });
    observer.observe(composer);
    return () => observer.disconnect();
  }, [composerRef, pinnedRef, threadRef, ignoreScrollIntentRef]);

  const surfaceStyle = sessionSurfaceStyle(
    innerHeight,
    visualViewportHeight,
    keyboardOpen,
  );

  return { keyboardOpen, keyboardHeight, surfaceStyle };
}
