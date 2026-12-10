import type { CSSProperties } from "react";
import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, fireEvent, act, waitFor } from "@testing-library/react";
import { useSheetExit } from "./useSheetExit";

function Harness({ onClose, cardStyle }: { onClose: () => void; cardStyle?: CSSProperties }) {
  const { scrimRef, cardRef, requestClose } = useSheetExit(onClose);
  return (
    <div ref={scrimRef} data-testid="scrim">
      <div ref={cardRef} data-testid="card" style={cardStyle}>
        <button type="button" onClick={requestClose}>close</button>
      </div>
    </div>
  );
}

function stubAnimate() {
  let resolve!: () => void;
  const finished = new Promise<void>((r) => { resolve = r; });
  const animate = vi.fn(() => ({ finished }));
  Object.defineProperty(Element.prototype, "animate", { configurable: true, writable: true, value: animate });
  return { animate, finish: () => resolve() };
}

function cardKeyframes(animate: ReturnType<typeof stubAnimate>["animate"]) {
  const calls = animate.mock.calls as unknown as [Keyframe[], KeyframeAnimationOptions][];
  return calls.find(([frames]) => frames[0].transform !== undefined)?.[0];
}

afterEach(() => { delete (Element.prototype as { animate?: unknown }).animate; });

describe("useSheetExit", () => {
  it.each([
    { label: "once when Element.animate is unavailable", clicks: 1, count: 1 },
    { label: "again after a reopen when Element.animate is unavailable", clicks: 2, count: 2 },
  ])("closes $label", ({ clicks, count }) => {
    const onClose = vi.fn();
    render(<Harness onClose={onClose} />);
    for (let i = 0; i < clicks; i += 1) fireEvent.click(screen.getByText("close"));
    expect(onClose).toHaveBeenCalledTimes(count);
  });

  it("calls onClose once after animation, ignores duplicate requests, and reopens", async () => {
    const { animate, finish } = stubAnimate();
    const onClose = vi.fn();
    render(<Harness onClose={onClose} />);
    fireEvent.click(screen.getByText("close"));
    fireEvent.click(screen.getByText("close"));
    expect(animate).toHaveBeenCalledTimes(2);
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => { finish(); });
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByText("close"));
    expect(animate).toHaveBeenCalledTimes(4);
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(2));
  });

  it("#1611 exits a resting card with the sheet-rise mirror, not a full drop", async () => {
    const { animate, finish } = stubAnimate();
    const onClose = vi.fn();
    render(<Harness onClose={onClose} />);
    fireEvent.click(screen.getByText("close"));
    expect(cardKeyframes(animate)).toEqual([{ opacity: 0, transform: "translateY(16px)" }]);
    expect(animate).toHaveBeenCalledWith(
      [{ opacity: 0 }],
      expect.objectContaining({ duration: 180, fill: "forwards" }),
    );
    await act(async () => { finish(); });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("#1611 keeps the full slide-down when the card is already dragged down", async () => {
    const { animate, finish } = stubAnimate();
    const onClose = vi.fn();
    render(<Harness onClose={onClose} cardStyle={{ transform: "translateY(120px)" }} />);
    fireEvent.click(screen.getByText("close"));
    expect(cardKeyframes(animate)).toEqual([{ transform: "translateY(100%)" }]);
    await act(async () => { finish(); });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("animates a card-only sheet and calls onClose after the exit finishes with no scrim (#1610)", async () => {
    const { animate, finish } = stubAnimate();
    const onClose = vi.fn();
    function CardOnlyHarness() {
      const { cardRef, requestClose } = useSheetExit(onClose);
      return (
        <div ref={cardRef} data-testid="card">
          <button type="button" onClick={requestClose}>close</button>
        </div>
      );
    }
    render(<CardOnlyHarness />);
    fireEvent.click(screen.getByText("close"));
    expect(animate).toHaveBeenCalledTimes(1);
    expect(cardKeyframes(animate)).toEqual([{ opacity: 0, transform: "translateY(16px)" }]);
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => { finish(); });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});