import { describe, it, expect } from "vitest";
import {
  isSessionKeyboardOpen,
  layoutViewportShrinksWithKeyboard,
  pinTranscriptToLiveEdge,
  restoreTranscriptGeometry,
  sessionKeyboardPadding,
  sessionSurfaceStyle,
  transcriptAtBottom,
  transcriptAtLiveEdge,
  SESSION_PIN_THRESHOLD_PX,
} from "./sessionViewport";

function thread(scrollTop: number, scrollHeight = 1200, clientHeight = 400) {
  const node = document.createElement("div");
  node.className = "session-thread";
  Object.defineProperty(node, "scrollHeight", { configurable: true, value: scrollHeight });
  Object.defineProperty(node, "clientHeight", { configurable: true, value: clientHeight });
  node.scrollTop = scrollTop;
  return node;
}

function webkitThread(settlesAt: (writeIndex: number) => number) {
  const node = document.createElement("div");
  let stored = settlesAt(0);
  let writes = -1;
  Object.defineProperty(node, "scrollHeight", { configurable: true, value: 1200 });
  Object.defineProperty(node, "clientHeight", { configurable: true, value: 400 });
  Object.defineProperty(node, "scrollTop", {
    configurable: true,
    get: () => stored,
    set(value: number) {
      writes += 1;
      stored = value === 0 ? settlesAt(writes) : value;
    },
  });
  return { node, writeCount: () => writes + 1 };
}

describe("sessionViewport", () => {
  it.each([
    [800, 480, true],
    [800, 750, false],
  ] as const)("detects keyboard open %#", (full, visible, open) => {
    expect(isSessionKeyboardOpen(full, visible)).toBe(open);
  });

  it("treats layout viewport shrink as already keyboard-aware (PWA / Android)", () => {
    expect(layoutViewportShrinksWithKeyboard(520, 500)).toBe(true);
    expect(sessionKeyboardPadding(520, 500, true)).toBe(0);
  });

  it.each([
    [800, 500, true, 0, 300],
    [800, 500, true, 20, 280],
    [800, 500, false, undefined, 0],
  ] as const)("sessionKeyboardPadding %#", (inner, vv, open, offset, padding) => {
    expect(sessionKeyboardPadding(inner, vv, open, offset)).toBe(padding);
  });

  it.each([
    [800, 800, false, undefined],
    [800, 500, true, { paddingBottom: 300 }],
    [500, 480, true, undefined],
  ] as const)("sessionSurfaceStyle %#", (inner, vv, open, style) => {
    expect(sessionSurfaceStyle(inner, vv, open)).toEqual(style);
  });

  it.each([
    [0, true],
    [-SESSION_PIN_THRESHOLD_PX, true],
    [-400, false],
  ] as const)("transcriptAtLiveEdge %#", (scrollTop, atEdge) => {
    expect(transcriptAtLiveEdge(thread(scrollTop))).toBe(atEdge);
  });

  it.each([
    [0, true],
    [-SESSION_PIN_THRESHOLD_PX, true],
    [-SESSION_PIN_THRESHOLD_PX - 1, false],
    [-400, false],
  ] as const)("transcriptAtBottom %#", (scrollTop, atBottom) => {
    expect(transcriptAtBottom(scrollTop, 1200, 400)).toBe(atBottom);
  });

  it("restores and pins reversed transcript scroll coordinates", () => {
    const bottom = thread(-120, 2000, 400);
    restoreTranscriptGeometry(bottom, { atBottom: true });
    expect(bottom.scrollTop).toBe(0);

    const preserved = thread(-320, 1400, 400);
    restoreTranscriptGeometry(preserved, {
      atBottom: false,
      scrollTop: -120,
      scrollHeight: 1200,
    });
    expect(preserved.scrollTop).toBe(-320);

    const pinned = thread(-800);
    pinTranscriptToLiveEdge(pinned);
    expect(pinned.scrollTop).toBe(0);
  });

  it.each([
    [(i: number) => (i === 0 ? -1 : 0), 0, 2],
    [() => -20, -20, 1],
  ] as const)("WebKit live-edge pinning %#", (settlesAt, expectedTop, minWrites) => {
    const { node, writeCount } = webkitThread(settlesAt);
    pinTranscriptToLiveEdge(node);
    expect(node.scrollTop).toBe(expectedTop);
    expect(writeCount()).toBeGreaterThanOrEqual(minWrites);
  });
});