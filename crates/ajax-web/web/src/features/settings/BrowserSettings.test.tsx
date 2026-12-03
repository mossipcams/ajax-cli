import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import BrowserSettings from "./BrowserSettings";
import * as api from "@/shared/lib/api";
import { ApiError } from "@/shared/lib/api";

const defaults: api.BrowserSettings = { mode: "headless", viewport: "mobile" };

beforeEach(() => {
  vi.spyOn(api, "fetchBrowserSettings").mockResolvedValue(defaults);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("BrowserSettings", () => {
  it("loads settings on mount", async () => {
    render(<BrowserSettings />);
    await waitFor(() =>
      expect(screen.getByTestId("browser-settings-mode-headless")).toHaveAttribute(
        "aria-pressed",
        "true",
      ),
    );
    expect(screen.getByTestId("browser-settings-viewport-mobile")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  });

  it("shows unavailable and disables controls when load fails", async () => {
    vi.spyOn(api, "fetchBrowserSettings").mockRejectedValue(new ApiError("http", "browser unavailable"));
    render(<BrowserSettings />);
    expect(await screen.findByText("Browser unavailable")).toBeInTheDocument();
    expect(screen.getByTestId("browser-settings-mode-headed")).toBeDisabled();
    expect(screen.getByTestId("browser-settings-restart")).toBeDisabled();
  });

  it("arms mode change and confirms with a patch POST", async () => {
    const updateSpy = vi.spyOn(api, "updateBrowserSettings").mockResolvedValue({
      mode: "headed",
      viewport: "mobile",
    });
    render(<BrowserSettings />);
    await waitFor(() =>
      expect(screen.getByTestId("browser-settings-mode-headless")).toBeEnabled(),
    );
    fireEvent.click(screen.getByTestId("browser-settings-mode-headed"));
    expect(screen.getByText("This will reload open tabs")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("browser-settings-confirm"));
    await waitFor(() =>
      expect(updateSpy).toHaveBeenCalledWith({ mode: "headed" }),
    );
    await waitFor(() =>
      expect(screen.getByTestId("browser-settings-mode-headed")).toHaveAttribute(
        "aria-pressed",
        "true",
      ),
    );
  });

  it("cancels an armed mode change", async () => {
    render(<BrowserSettings />);
    await waitFor(() =>
      expect(screen.getByTestId("browser-settings-mode-headed")).toBeEnabled(),
    );
    fireEvent.click(screen.getByTestId("browser-settings-mode-headed"));
    fireEvent.click(screen.getByTestId("browser-settings-cancel"));
    expect(screen.queryByText("This will reload open tabs")).not.toBeInTheDocument();
    expect(screen.getByTestId("browser-settings-mode-headless")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  });

  it("arms viewport change and confirms", async () => {
    const updateSpy = vi.spyOn(api, "updateBrowserSettings").mockResolvedValue({
      mode: "headless",
      viewport: "desktop",
    });
    render(<BrowserSettings />);
    await waitFor(() =>
      expect(screen.getByTestId("browser-settings-viewport-desktop")).toBeEnabled(),
    );
    fireEvent.click(screen.getByTestId("browser-settings-viewport-desktop"));
    fireEvent.click(screen.getByTestId("browser-settings-confirm"));
    await waitFor(() =>
      expect(updateSpy).toHaveBeenCalledWith({ viewport: "desktop" }),
    );
  });

  it("restarts the browser on a single tap", async () => {
    const restartSpy = vi.spyOn(api, "restartBrowser").mockResolvedValue();
    render(<BrowserSettings />);
    await waitFor(() =>
      expect(screen.getByTestId("browser-settings-restart")).toBeEnabled(),
    );
    fireEvent.click(screen.getByTestId("browser-settings-restart"));
    await waitFor(() => expect(restartSpy).toHaveBeenCalledOnce());
  });

  it("arms reset profile then confirms", async () => {
    const resetSpy = vi.spyOn(api, "resetBrowserProfile").mockResolvedValue();
    render(<BrowserSettings />);
    await waitFor(() =>
      expect(screen.getByTestId("browser-settings-reset")).toBeEnabled(),
    );
    fireEvent.click(screen.getByTestId("browser-settings-reset"));
    expect(screen.getByText("Signs you out of every site")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("browser-settings-reset-confirm"));
    await waitFor(() => expect(resetSpy).toHaveBeenCalledOnce());
  });

  it("links Open browser to the global route", async () => {
    render(<BrowserSettings />);
    expect(await screen.findByTestId("browser-settings-open")).toBeInTheDocument();
    expect(screen.getByTestId("browser-settings-open")).toHaveAttribute("href", "#/browser");
  });
});