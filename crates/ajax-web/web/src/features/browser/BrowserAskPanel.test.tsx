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
  const onSend = vi.fn();
  render(
    <BrowserAskPanel
      agent={agent}
      model={model}
      onAgentChange={onAgentChange}
      onModelChange={onModelChange}
      onSend={onSend}
    />,
  );
  return { onAgentChange, onModelChange, onSend };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("BrowserAskPanel", () => {
  it("lists four harness radios and marks the selected one checked", async () => {
    stubCatalog();
    renderPanel({ agent: "pi" });

    const group = screen.getByRole("radiogroup", { name: "Harness" });
    const radios = within(group).getAllByRole("radio");
    expect(radios.map((option) => option.textContent)).toEqual(["Codex", "Claude", "Cursor", "Pi"]);
    await waitFor(() => {
      expect(within(group).getByRole("radio", { name: "Pi" })).toHaveAttribute("aria-checked", "true");
    });
  });

  it("clicking a tab calls onAgentChange", () => {
    stubCatalog();
    const { onAgentChange } = renderPanel({ agent: "codex" });

    fireEvent.click(screen.getByRole("radio", { name: "Cursor" }));
    expect(onAgentChange).toHaveBeenCalledWith("cursor");
  });

  it("moves selection with ArrowRight", () => {
    stubCatalog();
    const { onAgentChange } = renderPanel({ agent: "codex" });

    fireEvent.keyDown(screen.getByRole("radio", { name: "Codex" }), { key: "ArrowRight" });
    expect(onAgentChange).toHaveBeenCalledWith("claude");
  });

  it("adopts the catalog default when the model is empty", async () => {
    stubCatalog();
    const { onModelChange } = renderPanel({ agent: "codex", model: "" });

    await waitFor(() => {
      expect(onModelChange).toHaveBeenCalledWith(CATALOG.default);
    });
  });

  it("shows the selected model's label in the chip", async () => {
    stubCatalog();
    renderPanel({ agent: "codex", model: "model-1" });

    await waitFor(() => {
      expect(screen.getByTestId("browser-ask-model")).toHaveTextContent("Model 1");
    });
  });

  it("opens the model menu from the chip and applies a picked row", async () => {
    stubCatalog();
    const { onModelChange } = renderPanel({ agent: "codex" });

    expect(screen.queryByTestId("browser-ask-menu")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("browser-ask-model"));

    const menu = await screen.findByTestId("browser-ask-menu");
    expect(menu).toBeInTheDocument();
    expect(screen.queryByText(/can see and drive this page/)).not.toBeInTheDocument();
    expect(menu).toHaveAttribute("aria-label", "Model");

    await waitFor(() => {
      expect(within(menu).getByRole("radio", { name: /Model 1/ })).toBeInTheDocument();
    });
    fireEvent.click(within(menu).getByRole("radio", { name: /Model 1/ }));

    expect(onModelChange).toHaveBeenCalledWith("model-1");
    expect(screen.queryByTestId("browser-ask-menu")).not.toBeInTheDocument();
  });

  it("closes the menu with Done", async () => {
    stubCatalog();
    renderPanel({ agent: "codex" });

    fireEvent.click(screen.getByTestId("browser-ask-model"));
    expect(await screen.findByTestId("browser-ask-menu")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("browser-ask-menu-done"));
    expect(screen.queryByTestId("browser-ask-menu")).not.toBeInTheDocument();
  });

  it("disables send while the input is empty", () => {
    stubCatalog();
    renderPanel({ agent: "codex" });

    expect(screen.getByTestId("browser-ask-send")).toBeDisabled();
  });

  it("sends trimmed text and clears the input on click", async () => {
    stubCatalog();
    const { onSend } = renderPanel({ agent: "codex" });

    fireEvent.change(screen.getByTestId("browser-ask-input"), { target: { value: "  find flights  " } });
    fireEvent.click(screen.getByTestId("browser-ask-send"));

    expect(onSend).toHaveBeenCalledWith("find flights");
    expect((screen.getByTestId("browser-ask-input") as HTMLTextAreaElement).value).toBe("");
  });

  it("submits on Enter but not on Shift+Enter", async () => {
    stubCatalog();
    const { onSend } = renderPanel({ agent: "codex" });
    const input = screen.getByTestId("browser-ask-input");

    fireEvent.change(input, { target: { value: "compare prices" } });
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    expect(onSend).not.toHaveBeenCalled();

    fireEvent.keyDown(input, { key: "Enter" });
    expect(onSend).toHaveBeenCalledWith("compare prices");
  });
});
