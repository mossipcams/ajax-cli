import { afterEach, describe, it, expect, vi } from "vitest";
import {
  COCKPIT_RELOAD_PARAM,
  COCKPIT_RELOAD_WATCH_MS,
  reloadCockpitDocument,
} from "./reloadCockpitDocument";

describe("reloadCockpitDocument", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("reloads the document shell, handles failures, and watches navigation (#1007)", () => {
    const replace = vi.fn();
    const location = { href: "https://ajax.local:8787/#/settings", replace } as unknown as Location;
    vi.spyOn(Date, "now").mockReturnValue(1_700_000_000_000);
    expect(reloadCockpitDocument(location)).toBe(true);
    expect(replace).toHaveBeenCalledExactlyOnceWith(
      `https://ajax.local:8787/?${COCKPIT_RELOAD_PARAM}=1700000000000#/settings`,
    );
    vi.spyOn(Date, "now").mockReturnValue(2);
    location.href = `https://ajax.local:8787/?${COCKPIT_RELOAD_PARAM}=1#/`;
    reloadCockpitDocument(location);
    expect(replace).toHaveBeenCalledWith(`https://ajax.local:8787/?${COCKPIT_RELOAD_PARAM}=2#/`);
    const failing = vi.fn(() => {
      throw new Error("blocked");
    });
    expect(
      reloadCockpitDocument({ href: "https://ajax.local:8787/#/", replace: failing } as unknown as Location),
    ).toBe(false);
    vi.useFakeTimers();
    const onNavigationMissed = vi.fn();
    vi.spyOn(Date, "now").mockReturnValue(9);
    expect(
      reloadCockpitDocument({ href: "https://ajax.local:8787/#/", replace: vi.fn() } as unknown as Location, {
        onNavigationMissed,
      }),
    ).toBe(true);
    expect(onNavigationMissed).not.toHaveBeenCalled();
    vi.advanceTimersByTime(COCKPIT_RELOAD_WATCH_MS - 1);
    expect(onNavigationMissed).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onNavigationMissed).toHaveBeenCalledOnce();
  });
});