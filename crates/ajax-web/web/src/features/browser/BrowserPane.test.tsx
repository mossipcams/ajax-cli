import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, act, waitFor, fireEvent } from "@testing-library/react";
import BrowserPane from "./BrowserPane";
import type { BrowserConnection } from "./browserConnection";

const connectTaskBrowser = vi.fn<
  (handle: string, events: unknown) => BrowserConnection
>();
vi.mock("./browserConnection", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./browserConnection")>();
  return { ...actual, connectTaskBrowser: (handle: string, events: unknown) => connectTaskBrowser(handle, events) };
});

const createImageBitmap = vi.fn(async () => ({
  width: 390,
  height: 844,
  close: vi.fn(),
}));

describe("BrowserPane", () => {
  let ack: ReturnType<typeof vi.fn>;
  let tap: ReturnType<typeof vi.fn>;
  let scroll: ReturnType<typeof vi.fn>;
  let touch: ReturnType<typeof vi.fn>;
  let text: ReturnType<typeof vi.fn>;
  let keyFn: ReturnType<typeof vi.fn>;
  let rafCallbacks: Array<FrameRequestCallback>;
  let connectionEvents: {
    onFrame: (buf: ArrayBuffer) => void;
    onTabs: (tabs: unknown[]) => void;
    onViewport: (w: number, h: number) => void;
    onAction: (kind: string, rect: unknown) => void;
    onStatus: (status: string) => void;
    onLock: (holder: unknown) => void;
    onMode?: (mode: string, viewport: string) => void;
    onAllTabs?: (tabs: unknown[]) => void;
    onError?: (message: string) => void;
    onFields?: (rects: unknown[]) => void;
    onOpen: () => void;
  };

  beforeEach(() => {
    ack = vi.fn();
    tap = vi.fn();
    scroll = vi.fn();
    touch = vi.fn();
    text = vi.fn();
    keyFn = vi.fn();
    rafCallbacks = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    connectTaskBrowser.mockReset();
    createImageBitmap.mockClear();
    vi.stubGlobal("createImageBitmap", createImageBitmap);
    const proto = HTMLCanvasElement.prototype as HTMLCanvasElement & {
      getContext: typeof HTMLCanvasElement.prototype.getContext;
    };
    proto.getContext = (() =>
      ({
        fillRect: vi.fn(),
        drawImage: vi.fn(),
      })) as typeof HTMLCanvasElement.prototype.getContext;
    vi.stubGlobal(
      "ResizeObserver",
      class MockResizeObserver {
        observe = vi.fn();
        disconnect = vi.fn();
      },
    );
    Object.defineProperty(window, "devicePixelRatio", { value: 2, configurable: true });
    connectionEvents = {
      onFrame: () => {},
      onTabs: () => {},
      onViewport: () => {},
      onAction: () => {},
      onStatus: () => {},
      onLock: () => {},
      onOpen: () => {},
    };
    connectTaskBrowser.mockImplementation((_handle, events) => {
      connectionEvents = events as typeof connectionEvents;
      return {
        ack: () => ack(),
        resize: vi.fn(),
        reconnectNow: vi.fn(),
        dispose: vi.fn(),
        take: vi.fn(),
        release: vi.fn(),
        tap: (...args: number[]) => tap(...args),
        scroll: (...args: number[]) => scroll(...args),
        touch: (phase: string, x: number, y: number) => touch(phase, x, y),
        text: (s: string) => text(s),
        key: (k: string) => keyFn(k),
        switchTab: vi.fn(),
        navigate: vi.fn(),
        history: vi.fn(),
      };
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("acks only after drawing a frame", async () => {
    render(<BrowserPane handle="web/fix" />);
    act(() => connectionEvents.onOpen());
    const buf = new ArrayBuffer(8);
    act(() => connectionEvents.onFrame(buf));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    await waitFor(() => expect(ack).toHaveBeenCalledTimes(1));
  });

  it("acks on decode failure", async () => {
    createImageBitmap.mockRejectedValueOnce(new Error("decode failed"));
    render(<BrowserPane handle="web/fix" />);
    act(() => connectionEvents.onOpen());
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(ack).toHaveBeenCalledTimes(1));
  });

  it("renders ripple scaled with letterbox offset", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 400,
      height: 800,
      top: 0,
      left: 0,
      right: 400,
      bottom: 800,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    act(() =>
      connectionEvents.onAction("click", { x: 10, y: 20, width: 30, height: 40 }),
    );
    const ripple = await screen.findByTestId("browser-ripple");
    const drawnScale = (400 / 390) * Math.min(1, 800 / 844);
    expect(Number.parseFloat(ripple.style.left)).toBeGreaterThan(10 * drawnScale * 0.5);
    expect(Number.parseFloat(ripple.style.top)).toBeGreaterThan(0);
    expect(Number.parseFloat(ripple.style.width)).toBeGreaterThan(0);
    expect(Number.parseFloat(ripple.style.width)).toBeLessThan(120);
  });

  it("shows empty state when tabs are empty and connected", () => {
    render(<BrowserPane handle="web/fix" />);
    act(() => {
      connectionEvents.onStatus("connected");
      connectionEvents.onTabs([]);
    });
    expect(screen.getByTestId("browser-empty")).toBeInTheDocument();
    expect(screen.getByText("No browser tab yet")).toBeInTheDocument();
  });

  it("uses custom empty title and hint when provided", () => {
    render(<BrowserPane handle="@global" emptyTitle="No page open" emptyHint="Enter an address above." />);
    act(() => {
      connectionEvents.onStatus("connected");
      connectionEvents.onTabs([]);
    });
    expect(screen.getByText("No page open")).toBeInTheDocument();
    expect(screen.getByText("Enter an address above.")).toBeInTheDocument();
  });

  it("forwards onError callback", () => {
    const onError = vi.fn();
    render(<BrowserPane handle="web/fix" onError={onError} />);
    act(() => connectionEvents.onError?.("something broke"));
    expect(onError).toHaveBeenCalledWith("something broke");
  });

  it("sends tap at page coords through letterboxed frame when driving", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 400,
      height: 800,
      top: 0,
      left: 0,
      right: 400,
      bottom: 800,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" driving />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 200, clientY: 400, pointerId: 1 });
    fireEvent.pointerUp(canvas, { clientX: 200, clientY: 400, pointerId: 1 });
    expect(tap).toHaveBeenCalledTimes(1);
    const [pageX, pageY] = tap.mock.calls[0];
    expect(pageX).toBeCloseTo(195, 0);
    expect(pageY).toBeCloseTo(422, 0);
  });

  it("focuses the keyboard input before sending a tap inside a field rect", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    const calls: string[] = [];
    const focusSpy = vi
      .spyOn(HTMLInputElement.prototype, "focus")
      .mockImplementation(() => calls.push("focus"));
    tap.mockImplementation(() => calls.push("tap"));
    const keyboardInputRef = { current: null as HTMLInputElement | null };
    render(<BrowserPane handle="web/fix" driving keyboardInputRef={keyboardInputRef} />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    act(() => {
      connectionEvents.onFields?.([{ x: 20, y: 20, width: 60, height: 40 }]);
    });
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 50, clientY: 40, pointerId: 10 });
    fireEvent.pointerUp(canvas, { clientX: 50, clientY: 40, pointerId: 10 });
    expect(tap).toHaveBeenCalledTimes(1);
    expect(calls).toEqual(["focus", "tap"]);
    expect(focusSpy).toHaveBeenCalledWith({ preventScroll: true });
  });


  it("keeps the keyboard input focused when a compatibility mousedown follows a field tap", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    const keyboardInputRef = { current: null as HTMLInputElement | null };
    render(<BrowserPane handle="web/fix" driving keyboardInputRef={keyboardInputRef} />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    act(() => {
      connectionEvents.onFields?.([{ x: 20, y: 20, width: 60, height: 40 }]);
    });
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 50, clientY: 40, pointerId: 14 });
    fireEvent.pointerUp(canvas, { clientX: 50, clientY: 40, pointerId: 14 });
    expect(screen.getByTestId("browser-keyboard-input")).toHaveFocus();
    const prevented = fireEvent.mouseDown(canvas);
    expect(prevented).toBe(false);
    expect(screen.getByTestId("browser-keyboard-input")).toHaveFocus();
  });

  it("blurs the keyboard input when tapping outside a field rect", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    const keyboardInputRef = { current: null as HTMLInputElement | null };
    render(<BrowserPane handle="web/fix" driving keyboardInputRef={keyboardInputRef} />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    act(() => {
      connectionEvents.onFields?.([{ x: 20, y: 20, width: 60, height: 40 }]);
    });
    (screen.getByTestId("browser-keyboard-input") as HTMLInputElement).focus();
    const calls: string[] = [];
    vi.spyOn(HTMLInputElement.prototype, "blur").mockImplementation(() => calls.push("blur"));
    tap.mockImplementation(() => calls.push("tap"));
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 300, clientY: 700, pointerId: 11 });
    fireEvent.pointerUp(canvas, { clientX: 300, clientY: 700, pointerId: 11 });
    expect(tap).toHaveBeenCalledTimes(1);
    expect(calls).toEqual(["blur", "tap"]);
  });

  it("never focuses the keyboard input on a drag", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" driving />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    act(() => {
      connectionEvents.onFields?.([{ x: 20, y: 20, width: 60, height: 40 }]);
    });
    const focusSpy = vi.spyOn(HTMLInputElement.prototype, "focus");
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 50, clientY: 40, pointerId: 12 });
    fireEvent.pointerMove(canvas, { clientX: 50, clientY: 120, pointerId: 12 });
    act(() => {
      for (const cb of rafCallbacks) cb(performance.now());
    });
    fireEvent.pointerUp(canvas, { clientX: 50, clientY: 120, pointerId: 12 });
    expect(focusSpy).not.toHaveBeenCalled();
    expect(tap).not.toHaveBeenCalled();
  });

  it("clears field rects when driving becomes false", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    const { rerender } = render(<BrowserPane handle="web/fix" driving />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    act(() => {
      connectionEvents.onFields?.([{ x: 20, y: 20, width: 60, height: 40 }]);
    });
    rerender(<BrowserPane handle="web/fix" driving={false} />);
    rerender(<BrowserPane handle="web/fix" driving />);
    const focusSpy = vi.spyOn(HTMLInputElement.prototype, "focus");
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 50, clientY: 40, pointerId: 13 });
    fireEvent.pointerUp(canvas, { clientX: 50, clientY: 40, pointerId: 13 });
    expect(tap).toHaveBeenCalledTimes(1);
    expect(focusSpy).not.toHaveBeenCalled();
  });

  it("coalesces drag scroll to one message per animation frame", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" driving />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 195, clientY: 500, pointerId: 2 });
    fireEvent.pointerMove(canvas, { clientX: 195, clientY: 460, pointerId: 2 });
    fireEvent.pointerMove(canvas, { clientX: 195, clientY: 420, pointerId: 2 });
    expect(scroll).not.toHaveBeenCalled();
    act(() => {
      for (const cb of rafCallbacks) cb(performance.now());
    });
    expect(scroll).toHaveBeenCalledTimes(1);
    const [, , , dy] = scroll.mock.calls[0];
    expect(dy).toBeGreaterThan(0);
    fireEvent.pointerUp(canvas, { clientX: 195, clientY: 420, pointerId: 2 });
  });

  it("sends keyboard text and key events when driving", () => {
    render(<BrowserPane handle="web/fix" driving />);
    const input = screen.getByTestId("browser-keyboard-input");
    fireEvent.input(input, { target: { value: "hi" } });
    expect(text).toHaveBeenCalledWith("hi");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(keyFn).toHaveBeenCalledWith("Enter");
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(keyFn).toHaveBeenCalledWith("ArrowUp");
  });

  it("sends exactly one text message when beforeinput and input fire for one character", () => {
    render(<BrowserPane handle="web/fix" driving />);
    const input = screen.getByTestId("browser-keyboard-input") as HTMLInputElement;
    input.dispatchEvent(
      new InputEvent("beforeinput", {
        bubbles: true,
        cancelable: true,
        data: "a",
        inputType: "insertText",
      }),
    );
    input.value = "a";
    fireEvent.input(input, { target: input });
    expect(text).toHaveBeenCalledTimes(1);
    expect(text).toHaveBeenCalledWith("a");
    expect(input.value).toBe("");
  });

  it("forwards onMode and onAllTabs callbacks", () => {
    const onMode = vi.fn();
    const onAllTabs = vi.fn();
    render(<BrowserPane handle="@global" onModeChange={onMode} onAllTabsChange={onAllTabs} />);
    act(() => connectionEvents.onMode?.("headed", "mobile"));
    act(() =>
      connectionEvents.onAllTabs?.([
        {
          id: "1",
          url: "https://example.com",
          title: "Ex",
          active: true,
          owner: "@global",
        },
      ]),
    );
    expect(onMode).toHaveBeenCalledWith("headed", "mobile");
    expect(onAllTabs).toHaveBeenCalledWith([
      {
        id: "1",
        url: "https://example.com",
        title: "Ex",
        active: true,
        owner: "@global",
      },
    ]);
  });

  it("does not send tap when not driving", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 195, clientY: 422, pointerId: 3 });
    fireEvent.pointerUp(canvas, { clientX: 195, clientY: 422, pointerId: 3 });
    expect(tap).not.toHaveBeenCalled();
  });

  it("sends touch start and end instead of tap in the mobile viewport", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" driving />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
      connectionEvents.onMode?.("headed", "mobile");
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 100, clientY: 200, pointerId: 20 });
    fireEvent.pointerUp(canvas, { clientX: 100, clientY: 200, pointerId: 20 });
    expect(touch).toHaveBeenCalledTimes(2);
    expect(touch.mock.calls[0]).toEqual(["start", 100, 200]);
    expect(touch.mock.calls[1]).toEqual(["end", 100, 200]);
    expect(tap).not.toHaveBeenCalled();
  });

  it("coalesces mobile drag into touch start, move, and end instead of scroll", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" driving />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
      connectionEvents.onMode?.("headed", "mobile");
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 195, clientY: 600, pointerId: 21 });
    fireEvent.pointerMove(canvas, { clientX: 195, clientY: 540, pointerId: 21 });
    fireEvent.pointerMove(canvas, { clientX: 195, clientY: 480, pointerId: 21 });
    expect(touch).toHaveBeenCalledTimes(1);
    act(() => {
      for (const cb of rafCallbacks) cb(performance.now());
    });
    expect(touch).toHaveBeenCalledTimes(2);
    expect(touch.mock.calls[1]).toEqual(["move", 195, 480]);
    fireEvent.pointerUp(canvas, { clientX: 195, clientY: 480, pointerId: 21 });
    expect(touch).toHaveBeenCalledTimes(3);
    expect(touch.mock.calls[2]).toEqual(["end", 195, 480]);
    expect(scroll).not.toHaveBeenCalled();
    expect(tap).not.toHaveBeenCalled();
  });

  it("focuses the keyboard input before touch end on a mobile field tap", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    const calls: string[] = [];
    vi.spyOn(HTMLInputElement.prototype, "focus").mockImplementation(() => calls.push("focus"));
    touch.mockImplementation((phase: string) => calls.push(`touch-${phase}`));
    const keyboardInputRef = { current: null as HTMLInputElement | null };
    render(<BrowserPane handle="web/fix" driving keyboardInputRef={keyboardInputRef} />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
      connectionEvents.onMode?.("headed", "mobile");
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    act(() => {
      connectionEvents.onFields?.([{ x: 20, y: 20, width: 60, height: 40 }]);
    });
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 50, clientY: 40, pointerId: 22 });
    fireEvent.pointerUp(canvas, { clientX: 50, clientY: 40, pointerId: 22 });
    expect(calls).toEqual(["touch-start", "focus", "touch-end"]);
    expect(touch).toHaveBeenCalledTimes(2);
  });

  it("sends touch cancel on pointercancel in the mobile viewport", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      width: 390,
      height: 844,
      top: 0,
      left: 0,
      right: 390,
      bottom: 844,
      x: 0,
      y: 0,
      toJSON() {
        return {};
      },
    } as DOMRect);
    render(<BrowserPane handle="web/fix" driving />);
    act(() => {
      connectionEvents.onViewport(390, 844);
      connectionEvents.onOpen();
      connectionEvents.onMode?.("headed", "mobile");
    });
    act(() => connectionEvents.onFrame(new ArrayBuffer(4)));
    await waitFor(() => expect(createImageBitmap).toHaveBeenCalled());
    const canvas = screen.getByTestId("browser-canvas");
    fireEvent.pointerDown(canvas, { clientX: 100, clientY: 200, pointerId: 23 });
    fireEvent.pointerMove(canvas, { clientX: 100, clientY: 260, pointerId: 23 });
    fireEvent.pointerCancel(canvas, { pointerId: 23 });
    expect(touch).toHaveBeenCalledTimes(2);
    expect(touch.mock.calls[0]).toEqual(["start", 100, 200]);
    expect(touch.mock.calls[1]).toEqual(["cancel", 100, 260]);
    expect(tap).not.toHaveBeenCalled();
    expect(scroll).not.toHaveBeenCalled();
  });
});