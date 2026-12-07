import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import {
  setSwipeEnterDirection,
  consumeSwipeEnterDirection,
  navigateHashWithEnter,
  navigateHashBack,
  swipeEnterClassName,
} from "./swipeEnter";

describe("swipeEnter", () => {
  beforeEach(() => {
    sessionStorage.clear();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    sessionStorage.clear();
  });

  it.each([
    ["left", "ajax-swipe-enter-left"],
    [null, ""],
  ] as const)("maps direction to outlet enter class %#", (direction, className) => {
    expect(swipeEnterClassName(direction)).toBe(className);
  });

  it("stores and consumes a direction once", () => {
    setSwipeEnterDirection("left");
    expect(consumeSwipeEnterDirection()).toBe("left");
    expect(consumeSwipeEnterDirection()).toBeNull();
  });

  it("stores enter direction before assigning hash", () => {
    navigateHashWithEnter("#/t/web%2Ffix-login", "left");
    expect(sessionStorage.getItem("ajax-swipe-enter")).toBe("left");
    expect(window.location.hash).toBe("#/t/web%2Ffix-login");
  });

  describe("history", () => {
    beforeEach(() => {
      history.replaceState(null, "", "/");
    });

    it("records the previous hash on the new history entry", () => {
      history.replaceState(null, "", "/#/");
      navigateHashWithEnter("#/t/web%2Ffix-login", "left");
      expect(location.hash).toBe("#/t/web%2Ffix-login");
      expect(history.state).toEqual({ ajaxPrevHash: "#/" });
    });

    it("calls history.back when going back to the recorded hash", () => {
      history.replaceState(null, "", "/#/");
      navigateHashWithEnter("#/t/web%2Ffix-login", "left");
      const back = vi.spyOn(history, "back").mockImplementation(() => {});
      navigateHashBack("#/");
      expect(back).toHaveBeenCalledOnce();
      expect(sessionStorage.getItem("ajax-swipe-enter")).toBe("right");
    });

    it("replaces the current entry when going back to a different hash", () => {
      history.replaceState(null, "", "/#/");
      navigateHashWithEnter("#/t/a", "left");
      navigateHashWithEnter("#/t/b", "left");
      const lengthBefore = history.length;
      const back = vi.spyOn(history, "back");
      navigateHashBack("#/");
      expect(back).not.toHaveBeenCalled();
      expect(location.hash).toBe("#/");
      expect(history.length).toBe(lengthBefore);
    });
  });
});