import { describe, it, expect, vi, afterEach } from "vitest";
import {
  MIN_TERMINAL_COLS,
  DEFAULT_FONT_SIZE,
  MIN_FONT_SIZE,
  MAX_FONT_SIZE,
  FONT_STORAGE_KEY,
  MOBILE_SCROLLBACK_LINES,
  DESKTOP_SCROLLBACK_LINES,
  parsePersistedFontSize,
  computeTerminalGeometry,
  terminalScrollbackLines,
} from "./terminalGeometry";

const H = { hostWidth: 390, hostHeight: 400, cellWidth: 8, cellHeight: 17, fontSize: 13 } as const;
const base = { proposedCols: 40, proposedRows: 12, ...H };

describe("terminalGeometry", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("pins limits used by TaskTerminal", () => {
    expect(MIN_TERMINAL_COLS).toBe(80);
    expect(DEFAULT_FONT_SIZE).toBe(13);
    expect(MIN_FONT_SIZE).toBe(7);
    expect(MAX_FONT_SIZE).toBe(20);
    expect(FONT_STORAGE_KEY).toBe("ajax.terminal.fontSize");
    expect(MOBILE_SCROLLBACK_LINES).toBe(2000);
    expect(DESKTOP_SCROLLBACK_LINES).toBe(10000);
  });

  it.each([[true, MOBILE_SCROLLBACK_LINES], [false, DESKTOP_SCROLLBACK_LINES]] as const)(
    "terminalScrollbackLines %#",
    (matches, expected) => {
      vi.stubGlobal("window", { matchMedia: vi.fn().mockReturnValue({ matches }) });
      expect(terminalScrollbackLines()).toBe(expected);
    },
  );

  it.each([
    [null, DEFAULT_FONT_SIZE],
    ["", DEFAULT_FONT_SIZE],
    ["abc", DEFAULT_FONT_SIZE],
    ["NaN", DEFAULT_FONT_SIZE],
    ["Infinity", DEFAULT_FONT_SIZE],
    ["6.9", DEFAULT_FONT_SIZE],
    ["20.1", DEFAULT_FONT_SIZE],
    ["7", 7],
    ["20", 20],
    ["13.5", 13.5],
  ] as const)("parsePersistedFontSize %#", (raw, expected) => {
    expect(parsePersistedFontSize(raw)).toBe(expected);
  });

  it.each([
    [{ proposedCols: 12.5, proposedRows: 24 }],
    [{ proposedCols: 0, proposedRows: 24 }],
    [{ proposedCols: 80, proposedRows: -1 }],
    [{ proposedCols: Number.NaN, proposedRows: 24 }],
    [{ ...base, hostWidth: 0 }],
    [{ ...base, hostHeight: 0 }],
    [{ ...base, cellWidth: 0 }],
    [{ ...base, cellHeight: 0 }],
  ] as const)("computeTerminalGeometry null %#", (input) => {
    expect(computeTerminalGeometry({ ...H, ...input })).toBeNull();
  });

  it.each([
    [100, 30, { cols: 100, rows: 30, scale: 1, logicalWidth: 390, logicalHeight: 400 }],
    [80, 24, { cols: 80, rows: 24, scale: 1, logicalWidth: 390, logicalHeight: 400 }],
  ] as const)("honors proposed dimensions %#", (cols, rows, expected) => {
    expect(computeTerminalGeometry({ proposedCols: cols, proposedRows: rows, ...H })).toEqual(expected);
  });

  it.each([[20, 80], [13, 87], [22, 80]] as const)("column target by font %#", (fontSize, cols) => {
    expect(computeTerminalGeometry({ ...base, hostWidth: 1000, fontSize })?.cols).toBe(cols);
  });

  it("scales geometry to host width and derives positive integer rows", () => {
    const wide = computeTerminalGeometry({ ...base, hostWidth: 1000 });
    expect(wide?.scale).toBe(1);
    expect(wide?.logicalWidth).toBe(1000);
    expect(wide?.logicalHeight).toBe(400);

    const narrow = computeTerminalGeometry(base);
    expect(narrow?.cols).toBe(87);
    const scale = 390 / (87 * 8);
    expect(narrow?.scale).toBeCloseTo(scale);
    expect(narrow?.scale).toBeLessThan(1);
    expect(narrow?.logicalWidth).toBeCloseTo(390 / scale);
    expect(narrow?.logicalHeight).toBeCloseTo(400 / scale);
    expect(narrow?.rows).toBe(Math.max(1, Math.ceil(400 / (17 * scale))));
    expect(computeTerminalGeometry({ ...base, hostHeight: 1 })?.rows).toBe(1);

    for (const sample of [
      base,
      { ...base, hostWidth: 1000 },
      { ...base, proposedCols: 1, proposedRows: 1, hostHeight: 1 },
      { proposedCols: 60, proposedRows: 20, hostWidth: 500, hostHeight: 200, cellWidth: 10, cellHeight: 20, fontSize: 10 },
    ]) {
      const result = computeTerminalGeometry(sample);
      expect(result?.rows).toBeGreaterThan(0);
      expect(Number.isInteger(result?.rows)).toBe(true);
    }
  });
});