import { describe, it, expect } from "vitest";
import { settledText } from "./reveal";
describe("settledText", () => {
  it.each([
    ["First paragraph.\n\nSecond partial", "First paragraph."],
    ["Still streaming", ""],
    ["Here:\n\n```sh\ncargo test\n\nnpm run web:test", "Here:"],
  ])("returns %j -> %j", (input, expected) => { expect(settledText(input)).toBe(expected); });
});