import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, act, waitFor } from "@testing-library/react";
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
  let connectionEvents: {
    onFrame: (buf: ArrayBuffer) => void;
    onTabs: (tabs: unknown[]) => void;
    onViewport: (w: number, h: number) => void;
    onAction: (kind: string, rect: unknown) => void;
    onStatus: (status: string) => void;
    onOpen: () => void;
  };

  beforeEach(() => {
    ack = vi.fn();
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
      onOpen: () => {},
    };
    connectTaskBrowser.mockImplementation((_handle, events) => {
      connectionEvents = events as typeof connectionEvents;
      return {
        ack: () => ack(),
        resize: vi.fn(),
        reconnectNow: vi.fn(),
        dispose: vi.fn(),
      };
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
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
    const drawnScale = (400 / 390) * Math.min(1, (800 / 844));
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
});