import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { createRefitController } from "./terminalRefit";

type FrameCallback = (time: number) => void;
let frameQueue: FrameCallback[] = [];
let nextFrameId = 1;
const frameCallbacks = new Map<number, FrameCallback>();

function flushFrame(): void {
  const callbacks = frameQueue.splice(0);
  frameCallbacks.clear();
  for (const callback of callbacks) callback(0);
}

function stubAnimationFrames(): void {
  vi.stubGlobal("requestAnimationFrame", (callback: FrameCallback) => {
    const id = nextFrameId++;
    frameCallbacks.set(id, callback);
    frameQueue.push(callback);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => {
    const callback = frameCallbacks.get(id);
    if (!callback) return;
    frameCallbacks.delete(id);
    const index = frameQueue.indexOf(callback);
    if (index >= 0) frameQueue.splice(index, 1);
  });
}

function createController(
  readSize: () => { cols: number; rows: number } | null = () => ({ cols: 87, rows: 24 }),
) {
  const fit = vi.fn();
  const sendResize = vi.fn();
  return { controller: createRefitController({ fit, readSize, sendResize }), fit, sendResize };
}

function settleBurst(controller: { requestRefit: () => void }): void {
  controller.requestRefit();
  flushFrame();
  flushFrame();
  vi.advanceTimersByTime(100);
}

beforeEach(() => {
  frameQueue = [];
  nextFrameId = 1;
  frameCallbacks.clear();
  stubAnimationFrames();
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("createRefitController", () => {
  it("coalesces same-frame bursts and fits on two frames", () => {
    const { controller, fit } = createController();
    controller.requestRefit();
    controller.requestRefit();
    flushFrame();
    expect(fit).toHaveBeenCalledTimes(1);
    flushFrame();
    expect(fit).toHaveBeenCalledTimes(2);
  });

  it("debounces PTY resize 100 ms after the last requestRefit", () => {
    const { controller, sendResize } = createController();
    controller.requestRefit();
    vi.advanceTimersByTime(99);
    expect(sendResize).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(sendResize).toHaveBeenCalledWith(87, 24);
    const second = createController();
    second.controller.requestRefit();
    vi.advanceTimersByTime(50);
    second.controller.requestRefit();
    vi.advanceTimersByTime(100);
    expect(second.sendResize).toHaveBeenCalledTimes(1);
  });

  it("deduplicates identical sizes, rejects invalid sizes, and reconnects dedupe", () => {
    const { controller, sendResize } = createController();
    settleBurst(controller);
    expect(sendResize).toHaveBeenCalledTimes(1);
    settleBurst(controller);
    expect(sendResize).toHaveBeenCalledTimes(1);
    const sized = createController(vi.fn(() => ({ cols: 100, rows: 30 })));
    settleBurst(sized.controller);
    expect(sized.sendResize).toHaveBeenCalledWith(100, 30);
    for (const size of [null, { cols: 0, rows: 24 }, { cols: 87.5, rows: 24 }] as const) {
      const invalid = createController(vi.fn(() => size));
      settleBurst(invalid.controller);
      expect(invalid.sendResize).not.toHaveBeenCalled();
    }
    controller.noteReconnect();
    settleBurst(controller);
    expect(sendResize).toHaveBeenCalledTimes(2);
  });

  it("cancels pending work on dispose and ignores later requests", () => {
    const { controller, fit, sendResize } = createController();
    controller.requestRefit();
    controller.dispose();
    flushFrame();
    vi.advanceTimersByTime(100);
    expect(fit).not.toHaveBeenCalled();
    expect(sendResize).not.toHaveBeenCalled();
    controller.requestRefit();
    flushFrame();
    expect(fit).not.toHaveBeenCalled();
  });
});