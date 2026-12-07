import { describe, expect, it } from "vitest";
import { filterTerminalInputReports } from "./terminalInputFilter";

const ESC = "\u001b";

describe("filterTerminalInputReports", () => {
  it("strips a flood of device-attribute replies to empty", () => {
    const flood =
      `${ESC}[>84;0;0c` +
      `${ESC}[>84;0;0c` +
      `${ESC}[?1;2c` +
      `${ESC}[>0;276;0c` +
      `${ESC}[?1;2c` +
      `${ESC}[>84;0;0c`;
    expect(filterTerminalInputReports(flood)).toBe("");
  });

  it.each([
    ["hello", "hello"],
    ["\r", "\r"],
    ["\u007f", "\u007f"],
    ["\u0003", "\u0003"],
    [`${ESC}[A`, `${ESC}[A`],
    [`${ESC}[1;5D`, `${ESC}[1;5D`],
  ] as const)("preserves %#", (input, expected) => {
    expect(filterTerminalInputReports(input)).toBe(expected);
  });

  it.each([
    [`hello${ESC}[?1;2cworld`, "helloworld"],
    [`a${ESC}[>84;0;0cb`, "ab"],
  ] as const)("strips embedded DA replies %#", (input, expected) => {
    expect(filterTerminalInputReports(input)).toBe(expected);
  });

  it("preserves bracketed paste envelopes and payload", () => {
    const bracketed = `${ESC}[200~paste content${ESC}[201~`;
    expect(filterTerminalInputReports(bracketed)).toBe(bracketed);
  });

  it.each([
    [ESC, ESC],
    [`${ESC}[`, `${ESC}[`],
    [`${ESC}[?`, `${ESC}[?`],
    [`${ESC}[1;5R`, `${ESC}[1;5R`],
    [`${ESC}[24;80R`, `${ESC}[24;80R`],
  ] as const)("leaves incomplete sequences %#", (input, expected) => {
    expect(filterTerminalInputReports(input)).toBe(expected);
  });
});