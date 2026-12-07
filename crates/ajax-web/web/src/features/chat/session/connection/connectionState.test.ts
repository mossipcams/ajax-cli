import { describe, expect, it } from "vitest";
import {
  assertConnectionState,
  connectionStateAllowsSend,
  initialConnectionState,
  type SessionConnectionState,
} from "./connectionState";

describe("connectionState", () => {
  it("starts in connecting", () => {
    expect(initialConnectionState()).toBe("connecting");
  });

  it.each(["connecting", "connected", "waiting", "failed", "disposed"] as SessionConnectionState[])(
    "assertConnectionState(%s) is identity",
    (state) => {
      expect(assertConnectionState(state)).toBe(state);
    },
  );

  it.each([
    ["connected", true],
    ["connecting", false],
    ["waiting", false],
    ["failed", false],
    ["disposed", false],
  ] as const)("connectionStateAllowsSend(%s) -> %s", (state, allowed) => {
    expect(connectionStateAllowsSend(state)).toBe(allowed);
  });
});