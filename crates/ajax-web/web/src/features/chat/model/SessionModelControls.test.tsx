import { describe, it, expect, vi, afterEach } from "vitest";
import { fireEvent, render, screen, within } from "@testing-library/react";
import SessionModelControls, { SessionModelPickers, hasSessionModelControls } from "./SessionModelControls";

const BRIDGE_OPTIONS = [
  { id: "model", category: "model", name: "Model", type: "select", currentValue: "grok-4.6", choices: [
    { value: "grok-4.6", name: "Grok 4.6" }, { value: "composer-2.5", name: "Composer 2.5" },
  ] },
  { id: "reasoning", category: "thought_level", name: "Effort", type: "select", currentValue: "high", choices: [
    { value: "high", name: "High" }, { value: "low", name: "Low" },
  ] },
  { id: "fast", category: "model_config", name: "Fast", type: "boolean", currentValue: false, choices: [] },
];

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe("SessionModelControls", () => {
  it("reports, renders, and applies bridge and Cursor controls", () => {
    expect(hasSessionModelControls("codex", BRIDGE_OPTIONS)).toBe(true);
    expect(hasSessionModelControls("codex", [])).toBe(false);
    expect(hasSessionModelControls("cursor", BRIDGE_OPTIONS)).toBe(true);

    let view = render(<SessionModelPickers agent="codex" options={[]} onApply={vi.fn()} />);
    expect(view.container).toBeEmptyDOMElement();
    view.unmount();

    const onApply = vi.fn();
    view = render(<SessionModelPickers agent="codex" options={BRIDGE_OPTIONS} onApply={onApply} />);
    const models = within(screen.getByTestId("session-config-model"));
    expect(models.getByRole("radio", { name: "Grok 4.6" })).toHaveAttribute("aria-checked", "true");
    fireEvent.click(models.getByRole("radio", { name: "Composer 2.5" }));
    expect(onApply).toHaveBeenCalledWith("model", "composer-2.5");
    view.unmount();

    view = render(
      <SessionModelPickers
        agent="codex"
        options={[BRIDGE_OPTIONS[0]!, { ...BRIDGE_OPTIONS[1]!, choices: [{ value: "high", name: "High" }] }]}
        onApply={vi.fn()}
      />,
    );
    expect(screen.queryByTestId("session-config-thought")).not.toBeInTheDocument();
    view.unmount();

    const bridgeApply = vi.fn();
    view = render(<SessionModelPickers agent="codex" options={BRIDGE_OPTIONS} onApply={bridgeApply} />);
    fireEvent.pointerDown(screen.getByRole("radio", { name: "Low" }), { pointerType: "touch" });
    expect(bridgeApply).toHaveBeenCalledWith("reasoning", "low");
    bridgeApply.mockClear();
    fireEvent.click(screen.getByRole("radio", { name: "Low" }));
    expect(bridgeApply).toHaveBeenCalledWith("reasoning", "low");
    fireEvent.click(within(screen.getByTestId("session-config-fast")).getByRole("radio", { name: "On" }));
    expect(bridgeApply).toHaveBeenCalledWith("fast", true);
    view.unmount();

    const cursorApply = vi.fn();
    view = render(
      <SessionModelPickers
        agent="cursor"
        confirmedModel="grok-4.6"
        options={[BRIDGE_OPTIONS[0]!, {
          ...BRIDGE_OPTIONS[1]!, currentValue: "xhigh",
          choices: [{ value: "xhigh", name: "Extra High" }, { value: "high", name: "High" }],
        }]}
        onApply={cursorApply}
      />,
    );
    fireEvent.click(within(screen.getByTestId("session-config-model")).getByRole("radio", { name: "Composer 2.5" }));
    expect(cursorApply).toHaveBeenCalledWith("model", "composer-2.5");
    fireEvent.click(screen.getByRole("radio", { name: "High" }));
    expect(cursorApply).toHaveBeenCalledWith("reasoning", "high");
    view.unmount();

    const fastApply = vi.fn();
    view = render(
      <SessionModelPickers
        agent="cursor"
        confirmedModel="composer-2.5"
        options={[BRIDGE_OPTIONS[0]!, {
          id: "fast", category: "model_config", name: "Fast", type: "select", currentValue: "false",
          choices: [{ value: "false", name: "Off" }, { value: "true", name: "Fast" }],
        }]}
        onApply={fastApply}
      />,
    );
    const fastOff = within(screen.getByTestId("session-config-fast"));
    expect(fastOff.getByRole("radio", { name: "Off" })).toHaveAttribute("aria-checked", "true");
    fireEvent.click(fastOff.getByRole("radio", { name: "On" }));
    expect(fastApply).toHaveBeenCalledWith("fast", "true");
    view.rerender(
      <SessionModelPickers
        agent="cursor"
        confirmedModel="composer-2.5"
        options={[BRIDGE_OPTIONS[0]!, {
          id: "fast", category: "model_config", name: "Fast", type: "select", currentValue: "true",
          choices: [{ value: "false", name: "Off" }, { value: "true", name: "Fast" }],
        }]}
        onApply={fastApply}
      />,
    );
    const fastOn = within(screen.getByTestId("session-config-fast"));
    expect(fastOn.getByRole("radio", { name: "On" })).toHaveAttribute("aria-checked", "true");
    fireEvent.click(fastOn.getByRole("radio", { name: "Off" }));
    expect(fastApply).toHaveBeenCalledWith("fast", "false");
  });
});

describe("SessionModelControls drag dismiss (#1616)", () => {
  const touch = (type: string, clientY: number, timeStamp = 0) => {
    const event = new Event(type, { bubbles: true });
    Object.defineProperty(event, "touches", { value: [{ clientY }] });
    Object.defineProperty(event, "timeStamp", { value: timeStamp });
    return event;
  };

  it("dismisses only when dragged past the threshold (#1616)", () => {
    const onOpenChange = vi.fn();
    render(
      <SessionModelControls
        open onOpenChange={onOpenChange} panelId="model-panel"
        confirmedModel="grok-4.6" options={BRIDGE_OPTIONS} onApply={vi.fn()}
      />,
    );
    const grab = screen.getByRole("heading", { name: "Model" });
    grab.dispatchEvent(touch("touchstart", 0));
    grab.dispatchEvent(touch("touchmove", 300));
    grab.dispatchEvent(touch("touchend", 0));
    expect(onOpenChange).toHaveBeenCalledWith(false);

    onOpenChange.mockClear();
    grab.dispatchEvent(touch("touchstart", 0, 0));
    grab.dispatchEvent(touch("touchmove", 20, 400));
    grab.dispatchEvent(touch("touchend", 20, 800));
    expect(onOpenChange).not.toHaveBeenCalled();
    expect(screen.getByTestId("model-switch-sheet")).toBeInTheDocument();
  });
});