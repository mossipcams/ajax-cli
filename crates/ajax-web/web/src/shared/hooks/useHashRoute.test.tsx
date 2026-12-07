import { describe, it, expect } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { useHashRoute } from "./useHashRoute";
import { parseRoute } from "@/shared/lib/routes";

describe("useHashRoute", () => {
  it("reads hash, updates on hashchange, preserves identity, and unmounts clean", () => {
    location.hash = "#/settings";
    expect(renderHook(() => useHashRoute()).result.current).toEqual(parseRoute(location.hash));

    location.hash = "#/";
    const { result, rerender, unmount } = renderHook(() => useHashRoute());
    expect(result.current).toEqual({ kind: "dashboard" });
    const before = result.current;
    act(() => {
      location.hash = "#/settings";
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(result.current).toEqual({ kind: "settings" });
    expect(result.current).not.toBe(before);
    rerender();
    rerender();
    const stable = result.current;
    rerender();
    expect(result.current).toBe(stable);
    unmount();
    act(() => {
      location.hash = "#/";
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(result.current).toEqual({ kind: "settings" });
  });
});