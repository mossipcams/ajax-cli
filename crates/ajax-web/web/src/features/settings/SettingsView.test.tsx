import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, screen, within } from "@testing-library/react";
import SettingsView from "./SettingsView";
import * as api from "@/shared/lib/api";
import * as diagnostics from "./diagnostics";
import * as clipboard from "@/shared/lib/clipboard";
import * as pushTest from "./pushTest";

const okCheck: diagnostics.DiagnosticCheck = { ok: true, status: 200, error: null, body: null };

function diagnosticsReport(
  checks: Record<string, diagnostics.DiagnosticCheck> = { health: okCheck },
): diagnostics.DiagnosticsReport {
  return {
    browser_mode: "Safari/browser",
    backend_url: "http://localhost:3000",
    navigator_onLine: true,
    app_version: null,
    location: "http://localhost:3000/",
    checks,
  };
}

function healthStage(
  name: api.HealthStage["name"],
  overrides: Partial<api.HealthStage> = {},
): api.HealthStage {
  return {
    name,
    budget_ms: 5000,
    count: 3,
    last_ms: 1200,
    p50_ms: 1100,
    p95_ms: 1500,
    failures: 0,
    unhealthy: false,
    reason: null,
    worst: null,
    ...overrides,
  };
}

const healthyHealthStatus = {
  report: {
    healthy: true,
    stages: [healthStage("create"), healthStage("agent_start"), healthStage("open")],
    api: [] as api.HealthApiGroup[],
  },
  rttMs: 12,
};

beforeEach(() => {
  vi.spyOn(api, "fetchAgentAuthStatus").mockResolvedValue({ harnesses: [] });
  vi.spyOn(api, "fetchUpdateOverview").mockRejectedValue(new Error("not under test"));
  vi.spyOn(api, "fetchHealthStatus").mockResolvedValue(healthyHealthStatus);
});

afterEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("SettingsView", () => {
  it("copies diagnostics only once under same-turn double click", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    let release!: () => void;
    const pending = new Promise((resolve) => {
      release = () => resolve(diagnosticsReport());
    });
    const spy = vi.spyOn(diagnostics, "buildDiagnosticsReport").mockReturnValue(pending as never);
    vi.spyOn(clipboard, "copyText").mockResolvedValue(true);
    render(<SettingsView />);
    const button = screen.getByRole("button", { name: "Copy diagnostics report" });
    button.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    button.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    expect(spy).toHaveBeenCalledOnce();
    release();
    await vi.waitFor(() => expect(screen.getByTestId("diagnostics-checks")).toBeInTheDocument());
  });

  it("copies diagnostics with a clipboard fallback message", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(diagnostics, "buildDiagnosticsReport").mockResolvedValue(diagnosticsReport());
    vi.spyOn(clipboard, "copyText").mockResolvedValue(false);
    const onResult = vi.fn();
    render(<SettingsView onResult={onResult} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy diagnostics report" }));
    await vi.waitFor(() =>
      expect(onResult).toHaveBeenCalledWith("Diagnostics ready to copy", null, false),
    );
  });

  it("renders a per-check summary with ok and failure rows after copying", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(diagnostics, "buildDiagnosticsReport").mockResolvedValue(
      diagnosticsReport({
        health: { ok: true, status: 200, error: null, body: null },
        version: { ok: true, status: 200, error: null, body: null },
        cockpit: { ok: false, status: 503, error: null, body: null },
        task: { ok: false, status: null, error: "Failed to fetch", body: null },
      }),
    );
    vi.spyOn(clipboard, "copyText").mockResolvedValue(true);
    render(<SettingsView />);
    expect(screen.queryByTestId("diagnostics-checks")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Copy diagnostics report" }));
    const summary = await vi.waitFor(() => screen.getByTestId("diagnostics-checks"));
    expect(within(summary).getAllByText("ok")).toHaveLength(2);
    expect(within(summary).getByText("cockpit")).toBeInTheDocument();
    expect(within(summary).getByText("HTTP 503")).toBeInTheDocument();
    expect(within(summary).getByText("task")).toBeInTheDocument();
    expect(within(summary).getByText("Failed to fetch")).toBeInTheDocument();
    expect(summary).not.toHaveTextContent("browser_mode");
  });

  it("keeps the full report JSON in a collapsed details element after copying", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(diagnostics, "buildDiagnosticsReport").mockResolvedValue(diagnosticsReport());
    vi.spyOn(clipboard, "copyText").mockResolvedValue(false);
    render(<SettingsView />);
    expect(screen.queryByTestId("diagnostics-report")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Copy diagnostics report" }));
    const details = await vi.waitFor(() => screen.getByTestId("diagnostics-report"));
    expect(details.tagName).toBe("DETAILS");
    expect(details).not.toHaveAttribute("open");
    expect(within(details).getByText("Show report")).toBeInTheDocument();
    expect(details).toHaveTextContent('"checks"');
  });

  it("renders Diagnostics debug info", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    render(<SettingsView />);
    expect(screen.getByTestId("dev-settings")).toBeInTheDocument();
    expect(screen.getByText("Diagnostics")).toBeInTheDocument();
  });

  it("toggles orchestration chat preference", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    render(<SettingsView />);
    expect(
      screen.getByText(
        "Supported agents run with full tool access and without approval prompts.",
      ),
    ).toBeInTheDocument();
    const toggle = screen.getByTestId("orchestration-chat-toggle");
    expect(toggle).toBeChecked();
    fireEvent.click(toggle);
    expect(toggle).not.toBeChecked();
    expect(localStorage.getItem("ajax.web.session.orchestrationChat")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle).toBeChecked();
    expect(localStorage.getItem("ajax.web.session.orchestrationChat")).toBe("true");
  });

  it("shows the app version once in the Diagnostics section", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    const meta = document.createElement("meta");
    meta.name = "ajax-app-version";
    meta.content = "0.42.0-test";
    document.head.appendChild(meta);

    render(<SettingsView />);
    const diagnosticsSection = screen.getByTestId("dev-settings");
    expect(within(diagnosticsSection).getByText("App version 0.42.0-test")).toBeInTheDocument();
    expect(screen.getAllByText(/App version/)).toHaveLength(1);

    meta.remove();
  });

  it("runs the declarative push test flow from the Actions button", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    const runSpy = vi.spyOn(pushTest, "runPushNotificationTest").mockImplementation(
      async (onStatus) => {
        onStatus("Scheduled — close or background the app now");
        return { ok: true };
      },
    );

    render(<SettingsView />);
    fireEvent.click(screen.getByRole("button", { name: "Test push notification" }));
    await vi.waitFor(() =>
      expect(screen.getByText("Push notification scheduled.")).toBeInTheDocument(),
    );
    expect(runSpy).toHaveBeenCalledOnce();
  });

  it("enables and disables push from Settings", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(pushTest, "enablePushNotifications").mockResolvedValue({ ok: true });
    vi.spyOn(pushTest, "disablePushNotifications").mockResolvedValue({ ok: true });
    vi.spyOn(pushTest, "getPushSubscriptionStatus")
      .mockResolvedValueOnce("disabled")
      .mockResolvedValueOnce("enabled")
      .mockResolvedValueOnce("disabled");

    render(<SettingsView />);
    const toggle = screen.getByRole("checkbox", { name: "Push notifications" });
    await vi.waitFor(() => expect(toggle).not.toBeChecked());
    fireEvent.click(toggle);
    await vi.waitFor(() =>
      expect(screen.getByText("Push notifications enabled.")).toBeInTheDocument(),
    );
    expect(toggle).toBeChecked();
    fireEvent.click(toggle);
    await vi.waitFor(() =>
      expect(screen.getByText("Push notifications disabled.")).toBeInTheDocument(),
    );
    expect(toggle).not.toBeChecked();
  });

  it("shows unavailable push status when pushManager is missing", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(pushTest, "getPushSubscriptionStatus").mockResolvedValue("unavailable");

    render(<SettingsView />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("push-subscription-status")).toHaveTextContent(/unavailable/i),
    );
    expect(screen.getByRole("checkbox", { name: "Push notifications" })).toBeInTheDocument();
  });

  it("shows server version from the version query", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "2.5.0",
    });

    render(<SettingsView />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("server-version")).toHaveTextContent("Server version 2.5.0"),
    );
  });

  it("shows a stale warning when app and server versions differ", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "2.5.0",
    });
    const meta = document.createElement("meta");
    meta.name = "ajax-app-version";
    meta.content = "2.4.0";
    document.head.appendChild(meta);

    render(<SettingsView />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("app-version-stale-warning")).toHaveTextContent(/reload/i),
    );

    meta.remove();
  });

  it("shows em dash app version and no stale warning for unreplaced version placeholder", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "2.5.0",
    });
    const meta = document.createElement("meta");
    meta.name = "ajax-app-version";
    meta.content = "__AJAX_APP_VERSION__";
    document.head.appendChild(meta);

    render(<SettingsView />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("server-version")).toHaveTextContent("Server version 2.5.0"),
    );
    const diagnosticsSection = screen.getByTestId("dev-settings");
    expect(within(diagnosticsSection).getByText("App version —")).toBeInTheDocument();
    expect(screen.queryByTestId("app-version-stale-warning")).not.toBeInTheDocument();

    meta.remove();
  });

  it("does not show a stale warning when app and server versions match", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "2.5.0",
    });
    const meta = document.createElement("meta");
    meta.name = "ajax-app-version";
    meta.content = "2.5.0";
    document.head.appendChild(meta);

    render(<SettingsView />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("server-version")).toHaveTextContent("Server version 2.5.0"),
    );
    expect(screen.queryByTestId("app-version-stale-warning")).not.toBeInTheDocument();

    meta.remove();
  });

  it("restarts Ajax web after two taps and reports success via onRestarted", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    const restartSpy = vi.spyOn(api, "restartServer").mockResolvedValue({ ok: true });
    const waitSpy = vi.spyOn(api, "waitForServerRestart").mockResolvedValue(true);
    const onRestarted = vi.fn();

    render(<SettingsView onRestarted={onRestarted} />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("server-version")).toHaveTextContent("Server version 1.0.0"),
    );
    const button = screen.getByRole("button", { name: "Restart Ajax web" });
    fireEvent.click(button);
    expect(screen.getByRole("button", { name: "Tap again to restart" })).toBeInTheDocument();
    expect(restartSpy).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Tap again to restart" }));
    await vi.waitFor(() => expect(restartSpy).toHaveBeenCalledOnce());
    expect(waitSpy).toHaveBeenCalledWith({ previousVersion: "1.0.0" });
    await vi.waitFor(() => expect(onRestarted).toHaveBeenCalledOnce());
  });

  it("reports restartServer failures via onResult", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(api, "restartServer").mockRejectedValue(new Error("restart denied"));
    const waitSpy = vi.spyOn(api, "waitForServerRestart");
    const onResult = vi.fn();

    render(<SettingsView onResult={onResult} />);
    fireEvent.click(screen.getByRole("button", { name: "Restart Ajax web" }));
    fireEvent.click(screen.getByRole("button", { name: "Tap again to restart" }));
    await vi.waitFor(() =>
      expect(onResult).toHaveBeenCalledWith("restart denied", null, true),
    );
    expect(waitSpy).not.toHaveBeenCalled();
  });

  it("shows push test errors from the helper", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(pushTest, "runPushNotificationTest").mockResolvedValue({
      ok: false,
      error: "Declarative push is not supported in this browser.",
    });

    render(<SettingsView />);
    fireEvent.click(screen.getByRole("button", { name: "Test push notification" }));
    await vi.waitFor(() =>
      expect(
        screen.getByText("Declarative push is not supported in this browser."),
      ).toBeInTheDocument(),
    );
  });

  it("shows an over-budget health stage with its reason", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(api, "fetchHealthStatus").mockResolvedValue({
      report: {
        healthy: false,
        stages: [
          healthStage("create", {
            unhealthy: true,
            last_ms: 12000,
            reason: "web/foo took 12.0s",
          }),
        ],
        api: [],
      },
      rttMs: 84,
    });
    render(<SettingsView />);
    const row = await vi.waitFor(() => screen.getByTestId("health-stage-create"));
    expect(row).toHaveAttribute("data-over-budget", "true");
    expect(row).toHaveTextContent("Create task");
    expect(row).toHaveTextContent("12.0s");
    expect(row).toHaveTextContent("web/foo took 12.0s");
  });

  it("shows healthy health stages without an over-budget flag", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    render(<SettingsView />);
    const row = await vi.waitFor(() => screen.getByTestId("health-stage-open"));
    expect(row).not.toHaveAttribute("data-over-budget");
    expect(row).toHaveTextContent("Open chat");
    expect(row).toHaveTextContent("1.2s");
    expect(row).toHaveTextContent("5.0s");
  });

  it("shows the server round trip line", async () => {
    vi.spyOn(api, "fetchVersion").mockResolvedValue({
      version: "1.0.0",
    });
    vi.spyOn(api, "fetchHealthStatus").mockResolvedValue({
      report: { healthy: true, stages: [], api: [] },
      rttMs: 84,
    });
    render(<SettingsView />);
    const rtt = await vi.waitFor(() => screen.getByTestId("health-rtt"));
    expect(rtt).toHaveTextContent("Server round trip 84 ms");
  });
});
