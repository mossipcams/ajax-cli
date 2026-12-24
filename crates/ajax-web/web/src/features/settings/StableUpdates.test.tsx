import { describe, it, expect, vi, afterEach } from "vitest";
import { render, fireEvent, screen, act } from "@testing-library/react";
import StableUpdates from "./StableUpdates";
import * as api from "@/shared/lib/api";
import { UPDATE_POLL_MS } from "@/shared/lib/polling";
import type { UpdateOverview, UpdateStatus } from "@/shared/lib/types";

function status(phase: UpdateStatus["phase"], message: string | null = null): UpdateStatus {
  return { phase, channel: "dev", message };
}

function overview(overrides: Partial<UpdateOverview> = {}): UpdateOverview {
  return {
    installed: { version: "0.61.0", channel: "release", commit: "0123456789abcdef" },
    available: { version: "0.61.0", tag: "ajax-cli-v0.61.0" },
    update_available: false,
    check_error: null,
    status: status("idle"),
    ...overrides,
  };
}

async function settle() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(UPDATE_POLL_MS);
  });
}

async function confirmStable(buttonName: string | RegExp) {
  fireEvent.click(await screen.findByRole("button", { name: buttonName }));
  fireEvent.click(screen.getByRole("button", { name: "Tap to confirm" }));
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("StableUpdates", () => {
  it("renders nothing when the stable service is not installed", async () => {
    vi.spyOn(api, "fetchUpdateOverview").mockResolvedValue(overview({ installed: null }));
    const { container } = render(<StableUpdates restartsThisInstance={false} />);
    await vi.waitFor(() => expect(api.fetchUpdateOverview).toHaveBeenCalledOnce());
    expect(container).toBeEmptyDOMElement();
  });

  it("shows installed and latest versions and hides Update when current", async () => {
    vi.spyOn(api, "fetchUpdateOverview").mockResolvedValue(overview());
    render(<StableUpdates restartsThisInstance={false} />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("stable-installed")).toHaveTextContent(
        "0.61.0 (release 0123456789ab)",
      ),
    );
    expect(screen.getByTestId("stable-available")).toHaveTextContent("0.61.0");
    expect(screen.queryByRole("button", { name: /Update to/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Test in Stable" })).toBeInTheDocument();
  });

  it("offers Update only for a newer release and requires confirmation", async () => {
    vi.spyOn(api, "fetchUpdateOverview").mockResolvedValue(
      overview({
        available: { version: "0.62.0", tag: "ajax-cli-v0.62.0" },
        update_available: true,
      }),
    );
    const start = vi.spyOn(api, "startUpdate").mockResolvedValue();
    render(<StableUpdates restartsThisInstance={false} />);
    const button = await screen.findByRole("button", { name: "Update to 0.62.0" });

    fireEvent.click(button);
    expect(start).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Tap to confirm" }));

    await vi.waitFor(() => expect(start).toHaveBeenCalledWith("release"));
  });

  it("keeps polling through restart outages and reloads this instance on success #850", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const fetchOverview = vi
      .spyOn(api, "fetchUpdateOverview")
      .mockResolvedValueOnce(overview())
      .mockResolvedValueOnce(overview({ status: status("downloading") }))
      .mockRejectedValueOnce(new Error("Failed to fetch"))
      .mockResolvedValueOnce(overview({ status: status("succeeded", "Updated to 0.61.0 (dev x)") }));
    vi.spyOn(api, "startUpdate").mockResolvedValue();
    const replace = vi.fn();
    vi.stubGlobal("location", {
      ...window.location,
      href: "https://ajax.local:8787/#/settings",
      origin: "https://ajax.local:8787",
      hash: "#/settings",
      replace,
    });
    render(<StableUpdates restartsThisInstance />);
    await confirmStable("Test in Stable");

    await settle();
    expect(screen.getByTestId("stable-update-status")).toHaveTextContent("Downloading…");
    expect(screen.getByRole("button", { name: "Test in Stable" })).toBeDisabled();
    await settle();
    await settle();

    expect(fetchOverview).toHaveBeenCalledTimes(4);
    expect(replace).toHaveBeenCalledTimes(1);
    const url = new URL(replace.mock.calls[0][0]);
    expect(url.origin).toBe("https://ajax.local:8787");
    expect(url.hash).toBe("#/settings");
    expect(/^\d+$/.test(url.searchParams.get("_r") ?? "")).toBe(true);
  });

  it("reports a rollback as an error on another instance", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.spyOn(api, "fetchUpdateOverview")
      .mockResolvedValueOnce(overview())
      .mockResolvedValueOnce(
        overview({ status: status("rolled_back", "service did not become healthy; restored 0.61.0") }),
      );
    vi.spyOn(api, "startUpdate").mockResolvedValue();
    const onResult = vi.fn();
    render(<StableUpdates restartsThisInstance={false} onResult={onResult} />);
    await confirmStable("Test in Stable");
    await settle();

    expect(onResult).toHaveBeenCalledWith(
      "service did not become healthy; restored 0.61.0",
      null,
      true,
    );
    expect(screen.getByTestId("stable-update-status")).toHaveTextContent("Rolled back");
    expect(screen.getByRole("button", { name: "Test in Stable" })).toBeEnabled();
  });

  it("surfaces a refused start such as active agent runs", async () => {
    vi.spyOn(api, "fetchUpdateOverview").mockResolvedValue(overview());
    vi.spyOn(api, "startUpdate").mockRejectedValue(new Error("an update is already in progress"));
    const onResult = vi.fn();
    render(<StableUpdates restartsThisInstance={false} onResult={onResult} />);
    await confirmStable("Test in Stable");

    await vi.waitFor(() =>
      expect(onResult).toHaveBeenCalledWith("an update is already in progress", null, true),
    );
  });

  it("resumes following an update already in progress", async () => {
    vi.spyOn(api, "fetchUpdateOverview").mockResolvedValue(
      overview({ status: status("verifying") }),
    );
    render(<StableUpdates restartsThisInstance={false} />);
    await vi.waitFor(() =>
      expect(screen.getByTestId("stable-update-status")).toHaveTextContent("Verifying checksum…"),
    );
    expect(screen.getByRole("button", { name: "Test in Stable" })).toBeDisabled();
  });
});