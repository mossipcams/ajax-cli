import { describe, it, expect, vi, beforeEach } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { createTerminalScrollSync } from "./terminalScrollSync";

function createFakeTerminal(rows = 24, bufferLength = rows) {
  let viewportY = 0;
  const scrollToBottom = vi.fn(() => {
    viewportY = Math.max(0, bufferLength - rows);
  });
  const scrollToLine = vi.fn((line: number) => {
    viewportY = line;
  });
  const term = {
    rows,
    cols: 80,
    buffer: {
      active: {
        get length() {
          return bufferLength;
        },
        get viewportY() {
          return viewportY;
        },
        getLine: () => ({ translateToString: () => "" }),
      },
    },
    scrollToBottom,
    scrollToLine,
  };
  return { term: term as unknown as Terminal, scrollToBottom, scrollToLine };
}

function createInteractionEl(height = 480, scrollHeight = height) {
  const el = document.createElement("div");
  Object.defineProperty(el, "clientHeight", { value: height, configurable: true });
  Object.defineProperty(el, "scrollHeight", { value: scrollHeight, configurable: true, writable: true });
  el.scrollTop = 0;
  return el;
}

function createScrollSync(
  term: Terminal,
  interactionEl = createInteractionEl(),
  spacerEl: HTMLElement | null = document.createElement("div"),
  onUnseenOutput = vi.fn(),
) {
  return {
    scrollSync: createTerminalScrollSync({
      interactionEl,
      spacerEl,
      getTerminal: () => term,
      onUnseenOutput,
    }),
    interactionEl,
    spacerEl,
    onUnseenOutput,
  };
}

beforeEach(() => vi.restoreAllMocks());

describe("createTerminalScrollSync", () => {
  it("syncSpacer sets spacer height to scrollbackLines * cellHeightPx", () => {
    const { term } = createFakeTerminal(24, 124);
    const interactionEl = createInteractionEl(480);
    const spacerEl = document.createElement("div");
    createScrollSync(term, interactionEl, spacerEl).scrollSync.syncSpacer();
    expect(spacerEl.style.height).toBe(`${100 * Math.max(1, 480 / 24)}px`);
  });

  it("applyOutput pins to scrollHeight that only appears after syncSpacer forces layout", () => {
    const { term, scrollToBottom } = createFakeTerminal(24, 80);
    const interactionEl = createInteractionEl(200, 200);
    const spacerEl = document.createElement("div");
    let scrollHeight = 200;
    Object.defineProperty(interactionEl, "scrollHeight", { configurable: true, get: () => scrollHeight });
    Object.defineProperty(interactionEl, "offsetHeight", {
      configurable: true,
      get() {
        const match = /^(\d+(?:\.\d+)?)px$/.exec(spacerEl.style.height);
        if (match) scrollHeight = 200 + Number(match[1]);
        return 200;
      },
    });
    createScrollSync(term, interactionEl, spacerEl).scrollSync.applyOutput();
    expect(scrollToBottom).toHaveBeenCalled();
    expect(scrollHeight).toBeGreaterThan(200);
    expect(interactionEl.scrollTop).toBe(scrollHeight - 200);
  });

  it("syncSpacer measures a real row instead of dividing clientHeight by ceil'd rows", () => {
    const { term } = createFakeTerminal(40, 1040);
    const interactionEl = createInteractionEl(382);
    const rows = document.createElement("div");
    rows.className = "xterm-rows";
    const row = document.createElement("div");
    row.getBoundingClientRect = () => ({ height: 9.777 }) as DOMRect;
    rows.appendChild(row);
    interactionEl.appendChild(rows);
    const spacerEl = document.createElement("div");
    createScrollSync(term, interactionEl, spacerEl).scrollSync.syncSpacer();
    expect(spacerEl.style.height).toBe(`${1000 * 9.777}px`);
    expect(spacerEl.style.height).not.toBe(`${1000 * (382 / 40)}px`);
  });

  it("syncSpacer is a no-op when spacerEl is null or the terminal is absent", () => {
    const { term } = createFakeTerminal(24, 100);
    createScrollSync(term, createInteractionEl(480), null).scrollSync.syncSpacer();
    const spacer = document.createElement("div");
    createTerminalScrollSync({
      interactionEl: createInteractionEl(),
      spacerEl: spacer,
      getTerminal: () => undefined,
      onUnseenOutput: vi.fn(),
    }).syncSpacer();
    expect(spacer.style.height).toBe("");
  });

  it("refreshFollow sets follow true at bottom, false when scrolled up, and clears unseen only at bottom", () => {
    const interactionEl = createInteractionEl(200, 1000);
    const onUnseenOutput = vi.fn();
    const scrollSync = createTerminalScrollSync({
      interactionEl,
      spacerEl: document.createElement("div"),
      getTerminal: () => undefined,
      onUnseenOutput,
    });
    interactionEl.scrollTop = 400;
    scrollSync.refreshFollow();
    expect(onUnseenOutput).not.toHaveBeenCalled();
    scrollSync.applyOutput();
    expect(onUnseenOutput).toHaveBeenCalledWith(true);
    onUnseenOutput.mockClear();
    interactionEl.scrollTop = 800;
    scrollSync.refreshFollow();
    expect(onUnseenOutput).toHaveBeenCalledWith(false);
  });

  it("applyOutput while following scrolls terminal and wrapper to bottom", () => {
    const { term, scrollToBottom } = createFakeTerminal(24, 80);
    const interactionEl = createInteractionEl(200, 1000);
    const onUnseenOutput = vi.fn();
    createScrollSync(term, interactionEl, document.createElement("div"), onUnseenOutput).scrollSync.applyOutput();
    expect(scrollToBottom).toHaveBeenCalled();
    expect(interactionEl.scrollTop).toBe(800);
    expect(onUnseenOutput).not.toHaveBeenCalledWith(true);
  });

  it("applyOutput while not following signals unseen output and does not scroll", () => {
    const { term, scrollToBottom } = createFakeTerminal(24, 80);
    const interactionEl = createInteractionEl(200, 1000);
    const onUnseenOutput = vi.fn();
    const { scrollSync } = createScrollSync(term, interactionEl, document.createElement("div"), onUnseenOutput);
    scrollSync.setFollowLive(false);
    const before = interactionEl.scrollTop;
    scrollSync.applyOutput();
    expect(scrollToBottom).not.toHaveBeenCalled();
    expect(interactionEl.scrollTop).toBe(before);
    expect(onUnseenOutput).toHaveBeenCalledWith(true);
  });

  it("onInteractionScroll is suppressed while setSyncingScroll(true)", () => {
    const { term, scrollToLine } = createFakeTerminal(24, 80);
    const interactionEl = createInteractionEl(200, 1000);
    interactionEl.scrollTop = 400;
    const { scrollSync } = createScrollSync(term, interactionEl);
    scrollSync.setSyncingScroll(true);
    scrollSync.onInteractionScroll();
    expect(scrollToLine).not.toHaveBeenCalled();
    scrollSync.setSyncingScroll(false);
    scrollSync.onInteractionScroll();
    expect(scrollToLine).toHaveBeenCalled();
  });

  it("onTermScroll is suppressed while syncing or while the wrapper drove the scroll", () => {
    const { term, scrollToLine } = createFakeTerminal(24, 80);
    const interactionEl = createInteractionEl(200, 1000);
    interactionEl.scrollTop = 400;
    const { scrollSync } = createScrollSync(term, interactionEl);
    scrollSync.setSyncingScroll(true);
    const top = interactionEl.scrollTop;
    scrollSync.onTermScroll();
    expect(interactionEl.scrollTop).toBe(top);
    scrollSync.setSyncingScroll(false);
    scrollToLine.mockImplementation(() => scrollSync.onTermScroll());
    scrollSync.onInteractionScroll();
    expect(scrollToLine).toHaveBeenCalled();
    expect(interactionEl.scrollTop).toBe(400);
  });
});