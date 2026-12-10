import { afterEach, describe, expect, it, vi } from "vitest";
import {
  createBrowserScreenWakeLockPlatform,
  setupScreenWakeLock,
  type ScreenWakeLockPlatform,
  type WakeLockSentinel,
} from "./screenWakeLock";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function fakeSentinel(): WakeLockSentinel & { release: ReturnType<typeof vi.fn> } {
  return {
    release: vi.fn(async () => {}),
    addEventListener() {},
    removeEventListener() {},
  };
}

function platform(overrides: Partial<ScreenWakeLockPlatform> = {}) {
  const requestWakeLock = vi.fn(async () => fakeSentinel());
  const visibilityHandlers = new Set<() => void>();
  const gestureHandlers = new Set<() => void>();
  let visible = true;
  const built: ScreenWakeLockPlatform = {
    isVisible: () => visible,
    requestWakeLock,
    addVisibilityListener(handler) {
      visibilityHandlers.add(handler);
      return () => visibilityHandlers.delete(handler);
    },
    addUserGestureListener(handler) {
      gestureHandlers.add(handler);
      return () => gestureHandlers.delete(handler);
    },
    ...overrides,
  };
  return {
    platform: built,
    requestWakeLock: vi.mocked(built.requestWakeLock),
    visibilityHandlers,
    gestureHandlers,
    get visible() {
      return visible;
    },
    set visible(next: boolean) {
      visible = next;
    },
  };
}

async function fireAll(handlers: Set<() => void>) {
  for (const handler of handlers) handler();
  await Promise.resolve();
}

describe("setupScreenWakeLock", () => {
  it("acquires, releases, re-acquires, retries on gesture, and cleans up", async () => {
    const sentinel = fakeSentinel();
    const ctx = platform({ requestWakeLock: vi.fn(async () => sentinel) });
    const cleanup = setupScreenWakeLock(ctx.platform);
    await Promise.resolve();
    expect(ctx.requestWakeLock).toHaveBeenCalledOnce();
    expect(sentinel.release).not.toHaveBeenCalled();
    ctx.visible = false;
    await fireAll(ctx.visibilityHandlers);
    expect(sentinel.release).toHaveBeenCalledOnce();
    ctx.visible = true;
    await fireAll(ctx.visibilityHandlers);
    expect(ctx.requestWakeLock).toHaveBeenCalledTimes(2);
    cleanup();
    await Promise.resolve();
    expect(sentinel.release).toHaveBeenCalledTimes(2);
    expect(ctx.visibilityHandlers.size).toBe(0);
    expect(ctx.gestureHandlers.size).toBe(0);
    const gestureCtx = platform({
      requestWakeLock: vi
        .fn()
        .mockRejectedValueOnce(new Error("gesture required"))
        .mockImplementation(async () => fakeSentinel()),
    });
    setupScreenWakeLock(gestureCtx.platform);
    await Promise.resolve();
    expect(gestureCtx.requestWakeLock).toHaveBeenCalledTimes(1);
    await fireAll(gestureCtx.gestureHandlers);
    expect(gestureCtx.requestWakeLock).toHaveBeenCalledTimes(2);
    const unsupported = setupScreenWakeLock(null);
    expect(unsupported).toBeTypeOf("function");
    unsupported();
    const denied = platform({
      requestWakeLock: vi.fn(async () => {
        throw new Error("denied");
      }),
    });
    expect(() => setupScreenWakeLock(denied.platform)).not.toThrow();
    await Promise.resolve();
    expect(denied.requestWakeLock).toHaveBeenCalledOnce();
    vi.stubGlobal("navigator", {});
    vi.stubGlobal("document", { visibilityState: "visible" });
    expect(createBrowserScreenWakeLockPlatform()).toBeNull();
    vi.stubGlobal("navigator", { wakeLock: { request: vi.fn() } });
    vi.stubGlobal("document", {
      visibilityState: "visible",
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    });
    expect(createBrowserScreenWakeLockPlatform()).not.toBeNull();
  });
});