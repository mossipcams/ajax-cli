import { describe, expect, it } from "vitest";
import { projectWireEvent, projectWireInput } from "./projectWireInput";

describe("projectWireInput", () => {
  it.each([
    [
      "agent message",
      { type: "message", role: "agent", text: "Hello", itemId: "i1" },
      { type: "agent_message", text: "Hello", itemId: "i1" },
    ],
    ["artifact drop", { type: "artifact", kind: "x", title: "Modes", body: "{}" }, null],
    [
      "ready frame",
      { type: "ready", busy: false, reset: true },
      { type: "session_ready", busy: false, reset: true },
    ],
  ] as const)("projectWireEvent: %s", (_label, input, expected) => {
    expect(projectWireEvent(input)).toEqual(expected);
  });

  it("maps snapshot reset to session_ready", () => {
    expect(
      projectWireInput({
        type: "snapshot",
        protocolVersion: 2,
        cursor: 0,
        model: "auto",
        turnState: "idle",
        reset: true,
      }),
    ).toEqual([{ type: "session_ready", reset: true, busy: false }]);
  });
});