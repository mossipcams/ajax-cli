import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import posthog from "posthog-js";
import { resetTelemetryContextForTests } from "./telemetryContext";
import {
  DEFAULT_POSTHOG_PROJECT_KEY,
  beginInteraction,
  capturePwaLaunch,
  capturePwaResume,
  captureRouteVisible,
  captureSwipe,
  endTapToFeedback,
  endTapToOperationComplete,
  initTelemetry,
  isNavigationPending,
  markNavigationStart,
  readAppVersion,
  resetTelemetryForTests,
  telemetryDistinctId,
  track,
} from "./telemetry";

vi.mock("posthog-js", () => ({
  default: { init: vi.fn(), identify: vi.fn(), register: vi.fn(), capture: vi.fn() },
}));

const mockedPosthog = vi.mocked(posthog);

beforeEach(() => {
  resetTelemetryForTests();
  resetTelemetryContextForTests();
  localStorage.clear();
  sessionStorage.clear();
  mockedPosthog.init.mockReset();
  mockedPosthog.identify.mockReset();
  mockedPosthog.register.mockReset();
  mockedPosthog.capture.mockReset();
  document.head.innerHTML = "";
  vi.stubEnv("VITE_POSTHOG_KEY", "phc_test_key");
  vi.stubEnv("VITE_POSTHOG_HOST", "");
});

afterEach(() => {
  resetTelemetryForTests();
  resetTelemetryContextForTests();
  localStorage.clear();
  sessionStorage.clear();
  vi.unstubAllEnvs();
});

const versionMeta = (content: string) => {
  document.head.innerHTML = `<meta name="ajax-app-version" content="${content}">`;
};

describe("telemetry", () => {
  it.each([
    ["1.2.3-test", "1.2.3-test"],
    ["__AJAX_APP_VERSION__", undefined],
  ] as const)("readAppVersion %#", (content, version) => {
    versionMeta(content);
    expect(readAppVersion()).toBe(version);
  });

  it("bootstraps PostHog from env, host, and version metadata", () => {
    vi.stubEnv("VITE_POSTHOG_KEY", "off");
    initTelemetry();
    expect(mockedPosthog.init).not.toHaveBeenCalled();

    resetTelemetryForTests();
    mockedPosthog.init.mockReset();
    vi.stubEnv("VITE_POSTHOG_KEY", "");
    initTelemetry();
    expect(mockedPosthog.init).toHaveBeenCalledWith(
      DEFAULT_POSTHOG_PROJECT_KEY,
      expect.objectContaining({
        api_host: "https://us.i.posthog.com",
        disable_session_recording: true,
      }),
    );

    resetTelemetryForTests();
    mockedPosthog.init.mockReset();
    vi.stubEnv("VITE_POSTHOG_KEY", "phc_test_key");
    versionMeta("9.8.7");
    initTelemetry();
    expect(mockedPosthog.init).toHaveBeenCalledWith("phc_test_key", {
      api_host: "https://us.i.posthog.com",
      defaults: "2026-05-30",
      autocapture: {
        css_selector_ignorelist: expect.arrayContaining([
          ".ph-no-autocapture",
          ".terminal-host",
        ]),
      },
      capture_performance: {
        web_vitals: true,
        web_vitals_allowed_metrics: ["LCP", "CLS", "FCP", "INP"],
      },
      disable_session_recording: true,
      capture_exceptions: false,
    });

    resetTelemetryForTests();
    mockedPosthog.init.mockReset();
    vi.stubEnv("VITE_POSTHOG_HOST", "https://eu.i.posthog.com");
    initTelemetry();
    expect(mockedPosthog.init).toHaveBeenCalledWith(
      "phc_test_key",
      expect.objectContaining({ api_host: "https://eu.i.posthog.com" }),
    );

    resetTelemetryForTests();
    mockedPosthog.identify.mockReset();
    mockedPosthog.register.mockReset();
    versionMeta("4.5.6");
    initTelemetry();
    expect(mockedPosthog.identify).toHaveBeenCalledWith(telemetryDistinctId(), {
      host: window.location.hostname,
      origin: window.location.origin,
      app_version: "4.5.6",
    });
    expect(mockedPosthog.register).toHaveBeenCalledWith(
      expect.objectContaining({
        standalone: expect.any(Boolean),
        install_id: expect.any(String),
        host: window.location.hostname,
        app_version: "4.5.6",
      }),
    );
  });

  it("only initializes once and fails soft when PostHog throws", () => {
    initTelemetry();
    initTelemetry();
    expect(mockedPosthog.init).toHaveBeenCalledTimes(1);
    mockedPosthog.init.mockImplementation(() => {
      throw new Error("network down");
    });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    resetTelemetryForTests();
    expect(() => initTelemetry()).not.toThrow();
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });

  it("tracks enriched cockpit events and tap feedback", () => {
    vi.stubEnv("VITE_POSTHOG_KEY", "off");
    initTelemetry();
    track("ajax_swipe", { direction: "left" });
    expect(mockedPosthog.capture).not.toHaveBeenCalled();

    resetTelemetryForTests();
    mockedPosthog.capture.mockReset();
    vi.stubEnv("VITE_POSTHOG_KEY", "phc_test_key");
    initTelemetry();
    track("ajax_swipe", { direction: "left", duration_ms: 120 });
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_swipe",
      expect.objectContaining({
        direction: "left",
        duration_ms: 120,
        event_id: expect.any(String),
        session_id: expect.any(String),
        install_id: expect.any(String),
        sequence: expect.any(Number),
        route: expect.any(String),
        route_kind: expect.any(String),
        host: expect.any(String),
        online: expect.any(Boolean),
        visibility: expect.any(String),
        pixel_ratio: expect.any(Number),
        viewport_w: expect.any(Number),
        viewport_h: expect.any(Number),
        standalone: expect.any(Boolean),
      }),
    );

    const id = beginInteraction("drop");
    endTapToFeedback(id, "confirm");
    endTapToOperationComplete(id, { ok: true, op: "drop" });
    const cancelled = beginInteraction("drop");
    endTapToFeedback(cancelled, "confirm");
    endTapToOperationComplete(cancelled, { ok: false, op: "drop", error_kind: "undo" });
    const failed = beginInteraction("review");
    endTapToOperationComplete(failed, { ok: false, op: "review", error_kind: "network" });
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_tap_to_feedback",
      expect.objectContaining({
        interaction_id: id,
        control: "drop",
        feedback_kind: "confirm",
        duration_ms: expect.any(Number),
      }),
    );
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_tap_to_operation_complete",
      expect.objectContaining({
        interaction_id: id,
        control: "drop",
        op: "drop",
        ok: true,
        outcome: "success",
        feedback_kind: "confirm",
        feedback_ms: expect.any(Number),
        duration_ms: expect.any(Number),
      }),
    );
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_tap_to_operation_complete",
      expect.objectContaining({ control: "drop", outcome: "cancelled", error_kind: "undo" }),
    );
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_tap_to_operation_complete",
      expect.objectContaining({ control: "review", outcome: "failed", error_kind: "network" }),
    );

    track("ajax_tap_to_feedback", { control: "run", terminal_output: "should drop" });
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_tap_to_feedback",
      expect.objectContaining({ control: "run" }),
    );
    expect(mockedPosthog.capture).not.toHaveBeenCalledWith(
      "ajax_tap_to_feedback",
      expect.objectContaining({ terminal_output: expect.anything() }),
    );
    track("ajax_swipe", {
      direction: "left",
      sequence: 999999,
      event_id: "caller-override",
      standalone: true,
    });
    const props = mockedPosthog.capture.mock.calls.at(-1)?.[1] as Record<string, unknown>;
    expect(props.event_id).not.toBe("caller-override");
    expect(props.sequence).not.toBe(999999);
    expect(typeof props.standalone).toBe("boolean");
  });

  it("records swipe, navigation, and PWA lifecycle events", () => {
    initTelemetry();
    captureSwipe({
      direction: "left",
      duration_ms: 180,
      distance_px: 120,
      page_width_px: 390,
      velocity_px_per_ms: 0.667,
      completed: true,
      cancelled: false,
      settle_ms: 220,
    });
    captureSwipe({
      direction: "right",
      duration_ms: 90,
      distance_px: 40,
      page_width_px: 390,
      velocity_px_per_ms: 0.444,
      completed: false,
      cancelled: true,
      settle_ms: 215,
    });
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_swipe",
      expect.objectContaining({
        completed: true,
        cancelled: false,
        page_width_px: 390,
        progress: 0.308,
        outcome: "completed",
      }),
    );
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_swipe",
      expect.objectContaining({
        completed: false,
        cancelled: true,
        page_width_px: 390,
        progress: 0.103,
        outcome: "cancelled",
      }),
    );

    markNavigationStart("#/", "hash");
    captureRouteVisible({ to_route: "#/t/h1" });
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_route_visible",
      expect.objectContaining({
        from_route: "#/",
        to_route: "#/t/h1",
        nav_trigger: "hash",
        route_kind: "task",
        duration_ms: expect.any(Number),
      }),
    );
    expect(isNavigationPending()).toBe(false);

    markNavigationStart("#/t/h1", "swipe");
    markNavigationStart(undefined, "hash");
    captureRouteVisible({ to_route: "#/settings" });
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_route_visible",
      expect.objectContaining({ nav_trigger: "hash", to_route: "#/settings" }),
    );

    const navEntry = {
      type: "navigate",
      domInteractive: 1234.7,
    } as PerformanceNavigationTiming;
    vi.spyOn(performance, "getEntriesByType").mockReturnValue([navEntry]);
    capturePwaLaunch(500);
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_pwa_launch",
      expect.objectContaining({
        duration_ms: 500,
        nav_type: "navigate",
        dom_interactive_ms: 1235,
      }),
    );
    vi.mocked(performance.getEntriesByType).mockRestore();

    capturePwaLaunch(900);
    capturePwaResume({
      hidden_ms: 1200,
      resume_to_visible_ms: 40,
      resume_to_cockpit_ms: 900,
      resume_debounce_ms: 750,
      online: true,
      cockpit_ok: true,
    });
    expect(
      mockedPosthog.capture.mock.calls.filter(([event]) => event === "ajax_pwa_launch"),
    ).toHaveLength(1);
    expect(mockedPosthog.capture).toHaveBeenCalledWith(
      "ajax_pwa_resume",
      expect.objectContaining({
        hidden_ms: 1200,
        resume_to_visible_ms: 40,
        resume_to_cockpit_ms: 900,
        resume_debounce_ms: 750,
        online: true,
        cockpit_ok: true,
      }),
    );
  });
});