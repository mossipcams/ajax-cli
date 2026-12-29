import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  BACK_FALLBACK_MS,
  navigateBack,
  navigateHash,
} from "./hashHistory";

beforeEach(() => {
  history.replaceState(null, "", "/");
});

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllTimers();
  vi.restoreAllMocks();
});

describe("navigateHash", () => {
  it("records the previous hash on the new entry", () => {
    navigateHash("#/a");
    navigateHash("#/b");
    expect(history.state).toMatchObject({ ajaxPrevHash: "#/a" });
    expect(location.hash).toBe("#/b");
  });

  it("is a no-op when navigating to the current hash", () => {
    navigateHash("#/current");
    const length = history.length;
    navigateHash("#/current");
    expect(history.length).toBe(length);
    expect(history.state).toMatchObject({ ajaxPrevHash: "" });
  });
});

describe("navigateBack", () => {
  it("calls history.back when the recorded hash matches", () => {
    history.replaceState({ ajaxPrevHash: "#/a" }, "", "/#b");
    const back = vi.spyOn(history, "back");
    navigateBack("#/a");
    expect(back).toHaveBeenCalledTimes(1);
  });

  it("replaces the entry when the recorded hash differs", () => {
    history.replaceState({ ajaxPrevHash: "#/a" }, "", "/#b");
    const back = vi.spyOn(history, "back");
    const length = history.length;
    navigateBack("#/c");
    expect(back).not.toHaveBeenCalled();
    expect(history.length).toBe(length);
    expect(location.hash).toBe("#/c");
  });

  it("falls back to replacing the entry when history.back does nothing", () => {
    vi.useFakeTimers();
    history.replaceState({ ajaxPrevHash: "#/a" }, "", "/#b");
    vi.spyOn(history, "back").mockImplementation(() => {});
    navigateBack("#/a");
    expect(location.hash).toBe("#b");
    vi.advanceTimersByTime(BACK_FALLBACK_MS);
    expect(location.hash).toBe("#/a");
  });

  it("does not run the fallback when a hashchange arrives first", () => {
    vi.useFakeTimers();
    history.replaceState({ ajaxPrevHash: "#/a" }, "", "/#b");
    vi.spyOn(history, "back").mockImplementation(() => {});
    navigateBack("#/a");
    window.dispatchEvent(new Event("hashchange"));
    vi.advanceTimersByTime(BACK_FALLBACK_MS);
    expect(location.hash).toBe("#b");
  });

  it("cancels the first guard when a second navigateBack starts", () => {
    vi.useFakeTimers();
    history.replaceState({ ajaxPrevHash: "#/a" }, "", "/#b");
    vi.spyOn(history, "back").mockImplementation(() => {});
    navigateBack("#/a");
    navigateBack("#/z");
    expect(location.hash).toBe("#/z");
    vi.advanceTimersByTime(BACK_FALLBACK_MS);
    expect(location.hash).toBe("#/z");
  });
});
