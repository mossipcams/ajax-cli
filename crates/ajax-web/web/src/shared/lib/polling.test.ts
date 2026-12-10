import { describe, it, expect } from "vitest";
import {
  REFRESH_INTERVAL_ACTIVE_MS,
  REFRESH_INTERVAL_TERMINAL_MS,
  REFRESH_INTERVAL_IDLE_MS,
  REFRESH_INTERVAL_HIDDEN_MS,
  VERSION_POLL_MS,
  VERSION_POLL_TERMINAL_MS,
  VERSION_POLL_HIDDEN_MS,
  RESTART_POLL_MS,
  UPDATE_TIMEOUT_MS,
  cockpitRefreshIntervalMs,
  versionPollIntervalMs,
} from "./polling";

describe("polling intervals", () => {
  it("selects refresh and version poll intervals by visibility and route", () => {
    const refreshCases = [
      [{ visibilityState: "hidden", routeKind: "dashboard" }, REFRESH_INTERVAL_HIDDEN_MS],
      [{ visibilityState: "hidden", routeKind: "task" }, REFRESH_INTERVAL_HIDDEN_MS],
      [{ visibilityState: "visible", routeKind: "task" }, REFRESH_INTERVAL_TERMINAL_MS],
      [{ visibilityState: "visible", routeKind: "session" }, REFRESH_INTERVAL_TERMINAL_MS],
      [{ visibilityState: "visible", routeKind: "settings" }, REFRESH_INTERVAL_IDLE_MS],
      [{ visibilityState: "visible", routeKind: "dashboard" }, REFRESH_INTERVAL_ACTIVE_MS],
      [{ visibilityState: "visible", routeKind: "project" }, REFRESH_INTERVAL_ACTIVE_MS],
      [
        { visibilityState: "visible", routeKind: "dashboard", fleetQuiet: true },
        REFRESH_INTERVAL_IDLE_MS,
      ],
      [{ visibilityState: "visible", routeKind: "project", fleetQuiet: true }, REFRESH_INTERVAL_IDLE_MS],
      [
        { visibilityState: "visible", routeKind: "dashboard", fleetQuiet: false },
        REFRESH_INTERVAL_ACTIVE_MS,
      ],
    ] as const;
    for (const [ctx, expected] of refreshCases) {
      expect(cockpitRefreshIntervalMs(ctx)).toBe(expected);
    }
    const versionCases = [
      [{ visibilityState: "hidden", routeKind: "dashboard" }, VERSION_POLL_HIDDEN_MS],
      [{ visibilityState: "hidden", routeKind: "task" }, VERSION_POLL_HIDDEN_MS],
      [{ visibilityState: "visible", routeKind: "task" }, VERSION_POLL_TERMINAL_MS],
      [{ visibilityState: "visible", routeKind: "dashboard" }, VERSION_POLL_MS],
      [{ visibilityState: "visible", routeKind: "project" }, VERSION_POLL_MS],
      [{ visibilityState: "visible", routeKind: "settings" }, VERSION_POLL_MS],
    ] as const;
    for (const [ctx, expected] of versionCases) {
      expect(versionPollIntervalMs(ctx)).toBe(expected);
    }
    expect({
      refreshHidden: REFRESH_INTERVAL_HIDDEN_MS,
      refreshTerminal: REFRESH_INTERVAL_TERMINAL_MS,
      refreshIdle: REFRESH_INTERVAL_IDLE_MS,
      refreshActive: REFRESH_INTERVAL_ACTIVE_MS,
      versionHidden: VERSION_POLL_HIDDEN_MS,
      versionTerminal: VERSION_POLL_TERMINAL_MS,
      versionDefault: VERSION_POLL_MS,
      restart: RESTART_POLL_MS,
      updateTimeout: UPDATE_TIMEOUT_MS,
    }).toEqual({
      refreshHidden: 60000,
      refreshTerminal: 10000,
      refreshIdle: 10000,
      refreshActive: 3000,
      versionHidden: 300_000,
      versionTerminal: 120_000,
      versionDefault: 30000,
      restart: 500,
      updateTimeout: 600_000,
    });
  });
});