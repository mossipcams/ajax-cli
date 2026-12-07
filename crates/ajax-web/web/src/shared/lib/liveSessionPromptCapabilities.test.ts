import { describe, expect, it } from "vitest";
import { parseLivePromptCapabilities } from "./liveSessionPromptCapabilities";

describe("parseLivePromptCapabilities", () => {
  it("parses advertised image and embeddedContext flags", () => {
    expect(parseLivePromptCapabilities({ image: true, embeddedContext: true })).toEqual({
      image: true,
      embeddedContext: true,
    });
  });

  it("returns explicit false defaults when nothing is advertised", () => {
    expect(parseLivePromptCapabilities({})).toEqual({
      image: false,
      embeddedContext: false,
    });
  });
});
