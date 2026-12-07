import { describe, it, expect, afterEach } from "vitest";
import {
  isWordChar,
  wordBoundsAtCol,
  selectionRangeBetweenCells,
  selectionRangeFromWordAnchor,
} from "./terminalTouchSelection";
import {
  isTerminalDoubleTapPending,
  isTerminalSelecting,
  isTerminalTouchTarget,
  setTerminalDoubleTapPending,
  setTerminalSelecting,
  shouldSuppressPageSwipe,
} from "@/shared/lib/terminalSelecting";

describe("isWordChar", () => {
  it.each([
    ["a", true],
    ["Z", true],
    ["9", true],
    ["-", true],
    ["_", true],
    ["é", true],
    [" ", false],
    [".", false],
    ["", false],
  ] as const)("classifies %j as %s", (char, expected) => {
    expect(isWordChar(char)).toBe(expected);
  });
});

describe("wordBoundsAtCol", () => {
  it("returns word span around the contact column", () => {
    expect(wordBoundsAtCol("hello world", 6)).toEqual({ start: 6, end: 11 });
  });

  it.each([
    ["hi   ", 4],
    ["", 0],
  ] as const)("returns null when column is past trimmed content (%j, %s)", (text, col) => {
    expect(wordBoundsAtCol(text, col)).toBeNull();
  });
});

describe("selectionRangeBetweenCells", () => {
  const cols = 80;

  it.each([
    ["forward on the same row", 5, 2, 10, 2, { col: 5, row: 2, length: 6 }],
    ["backward on the same row", 10, 2, 5, 2, { col: 5, row: 2, length: 6 }],
    ["rows using linear buffer offsets", 78, 0, 1, 1, { col: 78, row: 0, length: 4 }],
  ] as const)("selects %s", (_label, c1, r1, c2, r2, expected) => {
    expect(selectionRangeBetweenCells(c1, r1, c2, r2, cols)).toEqual(expected);
  });
});

describe("selectionRangeFromWordAnchor", () => {
  const cols = 80;

  it.each([
    [
      "keeps the full word while the finger stays inside it",
      7, 20, 13, 2, 2,
      { col: 7, row: 2, length: 13 },
    ],
    [
      "extends past the word end toward a later cell",
      7, 20, 30, 2, 2,
      { col: 7, row: 2, length: 24 },
    ],
  ] as const)("%s", (_label, anchor, wordEnd, cur, row, anchorRow, expected) => {
    expect(selectionRangeFromWordAnchor(anchor, wordEnd, cur, row, anchorRow, cols)).toEqual(expected);
  });
});

describe("terminalSelecting flag", () => {
  afterEach(() => {
    setTerminalSelecting(false);
    setTerminalDoubleTapPending(false);
  });

  it("toggles the document dataset used to suppress page swipe", () => {
    expect(isTerminalSelecting()).toBe(false);
    setTerminalSelecting(true);
    expect(isTerminalSelecting()).toBe(true);
    expect(document.documentElement.dataset.ajaxTerminalSelecting).toBe("1");
    setTerminalSelecting(false);
    expect(isTerminalSelecting()).toBe(false);
    expect(document.documentElement.dataset.ajaxTerminalSelecting).toBeUndefined();
  });

  it("suppresses swipe for pending double-tap only on terminal targets", () => {
    const host = document.createElement("div");
    host.className = "terminal-host";
    const outside = document.createElement("div");
    expect(isTerminalTouchTarget(host)).toBe(true);
    expect(isTerminalTouchTarget(outside)).toBe(false);

    setTerminalDoubleTapPending(true);
    expect(isTerminalDoubleTapPending()).toBe(true);
    expect(shouldSuppressPageSwipe(host)).toBe(true);
    expect(shouldSuppressPageSwipe(outside)).toBe(false);

    setTerminalDoubleTapPending(false);
    expect(shouldSuppressPageSwipe(host)).toBe(false);

    setTerminalSelecting(true);
    expect(shouldSuppressPageSwipe(outside)).toBe(true);
  });
});