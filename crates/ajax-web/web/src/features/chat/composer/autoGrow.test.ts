import { describe, it, expect } from "vitest";
import { autoGrow } from "./autoGrow";

describe("autoGrow", () => {
  it("grows and shrinks textarea height from scroll metrics", () => {
    const grow = document.createElement("textarea");
    Object.defineProperty(grow, "scrollHeight", { value: 120, configurable: true });
    Object.defineProperty(grow, "clientHeight", { value: 40, configurable: true });
    autoGrow(grow, false);
    expect(grow.style.height).toBe("120px");
    const shrink = document.createElement("textarea");
    shrink.style.height = "120px";
    Object.defineProperty(shrink, "scrollHeight", { value: 40, configurable: true });
    Object.defineProperty(shrink, "clientHeight", { value: 120, configurable: true });
    autoGrow(shrink, true);
    expect(shrink.style.height).toBe("40px");
  });
});