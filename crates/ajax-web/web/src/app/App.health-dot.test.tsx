import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen } from "@testing-library/react";
import App from "./App";
import * as api from "@/shared/lib/api";
import cockpit from "@/fixtures/cockpit.json";

function jsonResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: () => Promise.resolve(JSON.stringify(body)),
  };
}

describe("App health dot", () => {
  beforeEach(() => {
    window.location.hash = "";
    vi.stubGlobal(
      "WebSocket",
      class {
        readyState = 1;
        close() {}
        addEventListener() {}
        send() {}
      },
    );
    const fetchMock = vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path === "/api/cockpit") return Promise.resolve(jsonResponse(cockpit));
      if (path === "/api/version") return Promise.resolve(jsonResponse({ version: "v1" }));
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    });
    vi.stubGlobal("fetch", fetchMock);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("marks the Settings button when the health report is unhealthy", async () => {
    vi.spyOn(api, "fetchHealthStatus").mockResolvedValue({
      report: { healthy: false, stages: [], api: [] },
      rttMs: 8,
    });

    render(<App />);
    const button = await screen.findByRole("button", { name: "Settings, health issue" });
    expect(button).toHaveAttribute("data-health", "bad");
    expect(screen.getByTestId("settings-health-dot")).toBeInTheDocument();
  });

  it("keeps the Settings button plain when the health report is healthy", async () => {
    vi.spyOn(api, "fetchHealthStatus").mockResolvedValue({
      report: { healthy: true, stages: [], api: [] },
      rttMs: 8,
    });

    render(<App />);
    await vi.waitFor(() => expect(api.fetchHealthStatus).toHaveBeenCalledTimes(1));

    const button = await screen.findByRole("button", { name: "Settings" });
    expect(button).not.toHaveAttribute("data-health");
    expect(button).not.toHaveAttribute("aria-label");
    expect(screen.queryByTestId("settings-health-dot")).not.toBeInTheDocument();
  });
});