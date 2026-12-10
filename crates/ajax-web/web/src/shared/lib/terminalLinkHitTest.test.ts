import { describe, it, expect } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { findHttpLinkAtClient } from "./terminalLinkHitTest";

const COLS = 80;
const ROWS = 24;
const ORIGIN_X = 100;
const ORIGIN_Y = 50;

function createMockTerminal(options: {
  cols?: number;
  rows?: number;
  viewportY?: number;
  lineText: string;
  screenRect?: DOMRect;
  hostRect?: DOMRect;
}): { term: Terminal; hostEl: HTMLElement } {
  const cols = options.cols ?? COLS;
  const rows = options.rows ?? ROWS;
  const viewportY = options.viewportY ?? 0;
  const screenRect =
    options.screenRect ?? new DOMRect(ORIGIN_X, ORIGIN_Y, cols * 10, rows * 20);
  const hostRect = options.hostRect ?? screenRect;

  const screenEl = document.createElement("div");
  screenEl.className = "xterm-screen";
  screenEl.getBoundingClientRect = () => screenRect;

  const termEl = document.createElement("div");
  termEl.className = "xterm";
  termEl.appendChild(screenEl);

  const hostEl = document.createElement("div");
  hostEl.getBoundingClientRect = () => hostRect;

  const term = {
    cols,
    rows,
    element: termEl,
    buffer: {
      active: {
        viewportY,
        getLine: (row: number) => {
          if (row !== viewportY) return undefined;
          return { translateToString: () => options.lineText };
        },
      },
    },
  } as unknown as Terminal;

  return { term, hostEl };
}

function clickAtCol(lineText: string, col: number) {
  const { term, hostEl } = createMockTerminal({ lineText });
  const clientX = ORIGIN_X + (col + 0.5) * ((COLS * 10) / COLS);
  const clientY = ORIGIN_Y + 0.5 * ((ROWS * 20) / ROWS);
  return findHttpLinkAtClient(term, clientX, clientY, hostEl);
}

describe("findHttpLinkAtClient", () => {
  const linked = "hello https://example.com/path world";

  it("returns the URL when click coords are over an http(s) link", () => {
    expect(clickAtCol(linked, linked.indexOf("https://") + 10)).toEqual({
      url: "https://example.com/path",
    });
  });

  it("returns null when click coords are over non-URL text", () => {
    expect(clickAtCol(linked, 2)).toBeNull();
  });

  it("rejects non-http(s) schemes even if matched by regex", () => {
    const lineText = "see ftp://example.com/path here";
    expect(clickAtCol(lineText, lineText.indexOf("ftp://") + 2)).toBeNull();
  });

  it("trims common trailing punctuation from the matched URL", () => {
    const lineText = "visit https://example.com/path).";
    expect(clickAtCol(lineText, lineText.indexOf("https://") + 20)).toEqual({
      url: "https://example.com/path",
    });
  });
});