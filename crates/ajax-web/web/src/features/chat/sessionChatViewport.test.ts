import { describe, it, expect, afterEach } from "vitest";
import {
  claimSessionViewportOwnership,
  releaseSessionViewportOwnership,
  sessionSurfaceStyle,
  SESSION_VIEWPORT_ATTR,
} from "@/shared/lib/sessionViewport";

describe("session viewport helpers", () => {
  afterEach(() => {
    releaseSessionViewportOwnership();
  });

  it("claims and releases session viewport ownership on documentElement", () => {
    claimSessionViewportOwnership();
    expect(document.documentElement.getAttribute(SESSION_VIEWPORT_ATTR)).toBe("owned");
    releaseSessionViewportOwnership();
    expect(document.documentElement.hasAttribute(SESSION_VIEWPORT_ATTR)).toBe(false);
  });

  it.each([
    { inner: 800, height: 800, iosSafari: false, expected: undefined },
    { inner: 800, height: 500, iosSafari: true, expected: { paddingBottom: 300 } },
    { inner: 500, height: 480, iosSafari: true, expected: undefined },
  ])(
    "returns paddingBottom style only for iOS Safari keyboard band %#",
    ({ inner, height, iosSafari, expected }) => {
      expect(sessionSurfaceStyle(inner, height, iosSafari)).toEqual(expected);
    },
  );
});