import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, waitFor, fireEvent, within } from "@testing-library/react";
import BrowserAskPanel from "./BrowserAskPanel";

const CATALOG = {
  models: [
    { id: "model-0", label: "Model 0" },
    { id: "model-1", label: "Model 1" },
  ],
  default: "model-0",
};

function stubCatalog() {
  vi.stubGlobal(
    "fetch",
    vi.fn().mockResolvedValue({ ok: true, json: async () => CATALOG }),
  );
}

function renderPanel({ agent = "codex", model = "" }: { agent?: string; model?: string } = {}) {
  const onAgentChange = vi.fn();
  const onModelChange = vi.fn();
  const onStart = vi.fn();
  render(
    <BrowserAskPanel
      agent={agent}
      model={model}
      onAgentChange={onAgentChange}
      onModelChange={onModelChange}
      onStart={onStart}
    />,
  );
  return { onAgentChange, onModelChange, onStart };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("BrowserAskPanel", () => {
  it("lists the four harness options and reports selection", async () => {
    stubCatalog();
    const { onAgentChange } = renderPanel();

    const group = screen.getByRole("radiogroup", { name: "Harness" });
    expect(within(group).getAllByRole("radio").map((option) => option.textContent)).toEqual([
      "Codex",
      "Claude",
      "Cursor",
      "Pi",
    ]);

    await waitFor(() => {
      expect(screen.getByRole("radio", { name: /Model 0/ })).toBeInTheDocument();
    });

    fireEvent.click(within(group).getByRole("radio", { name: "Pi" }));
    expect(onAgentChange).toHaveBeenCalledWith("pi");
  });

  it("starts disabled with an empty model", async () => {
    stubCatalog();
    const { onModelChange } = renderPanel({ agent: "claude" });

    expect(screen.getByTestId("browser-ask-start")).toBeDisabled();

    await waitFor(() => {
      expect(onModelChange).toHaveBeenCalledWith(CATALOG.default);
    });
  });

  it("calls onStart when the model is set", () => {
    stubCatalog();
    const { onStart } = renderPanel({ agent: "claude", model: CATALOG.default });

    const start = screen.getByTestId("browser-ask-start");
    expect(start).toBeEnabled();

    fireEvent.click(start);
    expect(onStart).toHaveBeenCalledTimes(1);
  });
});
