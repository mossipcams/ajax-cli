import type { RefObject } from "react";

const COMPOSER_KEYBOARD_DISMISS_EXEMPT_SELECTOR =
  "button, a, input, textarea, select, [role='button'], summary, [data-testid='session-composer-hotbar']";

const COMPOSER_HOTBAR_INTERACTIVE_SELECTOR =
  "button, a, input, textarea, select, [role='button'], summary";

const COMPOSER_TAP_MOVEMENT_THRESHOLD_PX = 10;
const COMPOSER_DOWNWARD_DRAG_THRESHOLD_PX = 24;
const COMPOSER_TAP_CLICK_SUPPRESS_MS = 500;

export function isComposerKeyboardDismissTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return !target.closest(COMPOSER_KEYBOARD_DISMISS_EXEMPT_SELECTOR);
}

export function composerGestureMovedBeyondTap(dx: number, dy: number): boolean {
  return Math.hypot(dx, dy) > COMPOSER_TAP_MOVEMENT_THRESHOLD_PX;
}

export function composerGestureShouldDismissOnDownwardDrag(dx: number, dy: number): boolean {
  return dy >= COMPOSER_DOWNWARD_DRAG_THRESHOLD_PX && dy > Math.abs(dx);
}

const HOTBAR_CAPTURE_OPTIONS: AddEventListenerOptions = { capture: true, passive: false };

export function retainToolbarKeyboardOnCapture(root: HTMLElement, event: Event): void {
  if (!(event.target instanceof Node) || !root.contains(event.target)) return;
  const interactive =
    event.target instanceof HTMLElement &&
    event.target.closest(COMPOSER_HOTBAR_INTERACTIVE_SELECTOR);
  if (interactive && event.type === "touchstart") return;
  if (event.cancelable) event.preventDefault();
}

export function attachToolbarKeyboardRetention(root: HTMLElement): () => void {
  const handler = (event: Event) => retainToolbarKeyboardOnCapture(root, event);
  root.addEventListener("touchstart", handler, HOTBAR_CAPTURE_OPTIONS);
  root.addEventListener("pointerdown", handler, HOTBAR_CAPTURE_OPTIONS);
  return () => {
    root.removeEventListener("touchstart", handler, HOTBAR_CAPTURE_OPTIONS);
    root.removeEventListener("pointerdown", handler, HOTBAR_CAPTURE_OPTIONS);
  };
}

function blurComposer(composerRef: RefObject<HTMLTextAreaElement | null>) {
  composerRef.current?.blur();
}

export function attachComposerKeyboardDismiss(
  root: HTMLElement,
  composerRef: RefObject<HTMLTextAreaElement | null>,
): () => void {
  let startX = 0;
  let startY = 0;
  let active = false;
  let movedBeyondTap = false;
  let qualifiedDownwardDrag = false;
  let dismissed = false;
  let suppressNextClick = false;
  let suppressClickTimer: ReturnType<typeof setTimeout> | undefined;

  const clearSuppressClickTimer = () => {
    if (suppressClickTimer !== undefined) {
      clearTimeout(suppressClickTimer);
      suppressClickTimer = undefined;
    }
  };

  const armSuppressNextClick = () => {
    clearSuppressClickTimer();
    suppressNextClick = true;
    suppressClickTimer = setTimeout(() => {
      suppressNextClick = false;
      suppressClickTimer = undefined;
    }, COMPOSER_TAP_CLICK_SUPPRESS_MS);
  };

  const resetTouch = () => {
    active = false;
    movedBeyondTap = false;
    qualifiedDownwardDrag = false;
    dismissed = false;
  };

  const onTouchStart = (event: TouchEvent) => {
    clearSuppressClickTimer();
    suppressNextClick = false;
    if (event.touches.length !== 1) {
      resetTouch();
      return;
    }
    if (!isComposerKeyboardDismissTarget(event.target)) {
      resetTouch();
      return;
    }
    const touch = event.touches[0];
    active = true;
    dismissed = false;
    movedBeyondTap = false;
    qualifiedDownwardDrag = false;
    startX = touch.clientX;
    startY = touch.clientY;
  };

  const onTouchMove = (event: TouchEvent) => {
    if (!active || event.touches.length !== 1 || dismissed) return;
    const touch = event.touches[0];
    const dx = touch.clientX - startX;
    const dy = touch.clientY - startY;
    if (composerGestureMovedBeyondTap(dx, dy)) {
      movedBeyondTap = true;
    }
    if (composerGestureShouldDismissOnDownwardDrag(dx, dy)) {
      qualifiedDownwardDrag = true;
    }
  };

  const onTouchEnd = () => {
    if (!active) {
      resetTouch();
      return;
    }
    if (qualifiedDownwardDrag) {
      blurComposer(composerRef);
      dismissed = true;
    } else if (!movedBeyondTap) {
      armSuppressNextClick();
      blurComposer(composerRef);
    }
    resetTouch();
  };

  const onTouchCancel = () => {
    resetTouch();
  };

  const onClick = (event: MouseEvent) => {
    if (suppressNextClick) {
      suppressNextClick = false;
      return;
    }
    if (event.button !== 0) return;
    if (!isComposerKeyboardDismissTarget(event.target)) return;
    blurComposer(composerRef);
  };

  const touchOptions: AddEventListenerOptions = { passive: true };
  root.addEventListener("touchstart", onTouchStart, touchOptions);
  root.addEventListener("touchmove", onTouchMove, touchOptions);
  root.addEventListener("touchend", onTouchEnd, touchOptions);
  root.addEventListener("touchcancel", onTouchCancel, touchOptions);
  root.addEventListener("click", onClick);

  return () => {
    clearSuppressClickTimer();
    root.removeEventListener("touchstart", onTouchStart);
    root.removeEventListener("touchmove", onTouchMove);
    root.removeEventListener("touchend", onTouchEnd);
    root.removeEventListener("touchcancel", onTouchCancel);
    root.removeEventListener("click", onClick);
  };
}
