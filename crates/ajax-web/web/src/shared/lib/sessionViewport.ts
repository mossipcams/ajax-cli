const SESSION_KEYBOARD_OPEN_PX = 100;
const MIN_USABLE_VIEWPORT_PX = 50;
export const SESSION_PIN_THRESHOLD_PX = 16;
export const SESSION_VIEWPORT_ATTR = "data-session-viewport";
export const LIVE_EDGE_PIN_BAND_PX = 2;

function transcriptScrollBottom(
  scrollTop: number,
  scrollHeight: number,
  clientHeight: number,
): number {
  const maxScroll = Math.max(0, scrollHeight - clientHeight);
  return -Math.min(0, Math.max(scrollTop, -maxScroll));
}

export function transcriptAtBottom(
  scrollTop: number,
  scrollHeight: number,
  clientHeight: number,
  threshold = SESSION_PIN_THRESHOLD_PX,
): boolean {
  return transcriptScrollBottom(scrollTop, scrollHeight, clientHeight) <= threshold;
}

export function transcriptAtLiveEdge(
  thread: HTMLElement,
  threshold = SESSION_PIN_THRESHOLD_PX,
): boolean {
  return transcriptAtBottom(thread.scrollTop, thread.scrollHeight, thread.clientHeight, threshold);
}

export function claimSessionViewportOwnership(): void {
  if (typeof document === "undefined") return;
  document.documentElement.setAttribute(SESSION_VIEWPORT_ATTR, "owned");
}

export function releaseSessionViewportOwnership(): void {
  if (typeof document === "undefined") return;
  document.documentElement.removeAttribute(SESSION_VIEWPORT_ATTR);
}

export function layoutViewportShrinksWithKeyboard(
  innerHeight: number,
  visualViewportHeight: number,
): boolean {
  return innerHeight - visualViewportHeight < 50;
}

export function isSessionKeyboardOpen(
  fullHeight: number,
  visualViewportHeight: number,
): boolean {
  if (visualViewportHeight < MIN_USABLE_VIEWPORT_PX) return false;
  return fullHeight - visualViewportHeight > SESSION_KEYBOARD_OPEN_PX;
}

export function sessionKeyboardPadding(
  innerHeight: number,
  visualViewportHeight: number,
  keyboardOpen: boolean,
  safeBottomPx = 0,
): number {
  if (!keyboardOpen) return 0;
  if (layoutViewportShrinksWithKeyboard(innerHeight, visualViewportHeight)) return 0;
  return Math.max(0, innerHeight - visualViewportHeight - safeBottomPx);
}

export function sessionSurfaceStyle(
  innerHeight: number,
  visualViewportHeight: number,
  keyboardOpen: boolean,
  safeBottomPx = 0,
): { paddingBottom: number } | undefined {
  const paddingBottom = sessionKeyboardPadding(
    innerHeight,
    visualViewportHeight,
    keyboardOpen,
    safeBottomPx,
  );
  return paddingBottom > 0 ? { paddingBottom } : undefined;
}
