import { describe, expect, it } from "vitest";
import { sanitizeTelemetryProps } from "./telemetryFilter";

describe("sanitizeTelemetryProps", () => {
  it.each([
    [
      { control: "drop", ok: true, duration_ms: 120, direction: "left" },
      { control: "drop", ok: true, duration_ms: 120, direction: "left" },
    ],
    [
      {
        control: "run",
        terminal_output: "secret buffer",
        prompt_text: ">",
        api_token: "abc",
      },
      { control: "run" },
    ],
    [
      { control: "run", note: "git commit -m fix" },
      { control: "run" },
    ],
    [
      {
        control: "run",
        note: "phc_uQFMpY3C9L9Dj4wLqudjNyJVBwAdCisMyUkZ6EqhxWxB",
      },
      { control: "run" },
    ],
    [
      {
        control: "run",
        note: "line1\nline2 with terminal-like multiline output content",
      },
      { control: "run" },
    ],
    [
      { control: "drop", error_kind: undefined, op: null },
      { control: "drop" },
    ],
  ] as const)("sanitizes props %#", (input, expected) => {
    expect(sanitizeTelemetryProps(input)).toEqual(expected);
  });
});