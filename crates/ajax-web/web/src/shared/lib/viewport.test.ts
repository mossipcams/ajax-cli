import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { initViewport, isKeyboardOpen, resetDocumentScroll } from "./viewport";

const vvListeners: Record<string, Array<() => void>> = {};
let vvHeight = 800;
let vvOffsetTop = 0;
let visibilityState: DocumentVisibilityState = "visible";
let disposers: Array<() => void> = [];

function dispatchVV(type: string) {
  for (const handler of vvListeners[type] ?? []) handler();
}

function setVisibilityState(state: DocumentVisibilityState) {
  visibilityState = state;
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    get: () => visibilityState,
  });
}

function dispatchVisibilityChange() {
  document.dispatchEvent(new Event("visibilitychange"));
}

function start(): () => void {
  const dispose = initViewport();
  disposers.push(dispose);
  return dispose;
}

function settleClose() {
  vi.advanceTimersByTime(400);
}

function openKeyboard(height = 480) {
  vvHeight = height;
  dispatchVV("resize");
}

function closeKeyboard(height = 800) {
  vvHeight = height;
  dispatchVV("resize");
  settleClose();
}

function touchEvent(
  type: string,
  touches: Array<{ clientX: number; clientY: number }>,
  scale?: number,
) {
  const event = new Event(type, { cancelable: true });
  Object.defineProperty(event, "touches", { value: touches });
  if (scale !== undefined) Object.defineProperty(event, "scale", { value: scale });
  return event;
}

beforeEach(() => {
  vi.useFakeTimers();
  for (const key of Object.keys(vvListeners)) delete vvListeners[key];
  vvHeight = 800;
  vvOffsetTop = 0;
  visibilityState = "visible";
  disposers = [];
  document.documentElement.className = "";
  document.documentElement.removeAttribute("style");
  document.documentElement.removeAttribute("data-session-viewport");
  setVisibilityState("visible");
  vi.stubGlobal("visualViewport", {
    get height() {
      return vvHeight;
    },
    get offsetTop() {
      return vvOffsetTop;
    },
    addEventListener: (type: string, handler: () => void) => {
      (vvListeners[type] ??= []).push(handler);
    },
    removeEventListener: vi.fn(),
  });
  window.scrollTo = vi.fn();
});

afterEach(() => {
  for (const dispose of disposers) dispose();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("initViewport", () => {
  it.each([
    ["--app-height", () => {}, "800px"],
    ["--app-top", () => {
      vvOffsetTop = 44;
    }, "44px"],
  ] as const)("sets %s from visualViewport on init", (prop, prep, expected) => {
    prep();
    start();
    expect(document.documentElement.style.getPropertyValue(prop)).toBe(expected);
  });

  it("updates --app-top when the visual viewport scrolls", () => {
    start();
    vvOffsetTop = 72;
    dispatchVV("scroll");
    expect(document.documentElement.style.getPropertyValue("--app-top")).toBe("72px");
  });

  it("flags keyboard-open on collapse and clears it when the viewport settles", () => {
    start();
    openKeyboard();
    expect(document.documentElement.classList.contains("keyboard-open")).toBe(true);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("480px");
    expect(window.scrollTo).toHaveBeenCalledWith(0, 0);
    closeKeyboard();
    expect(document.documentElement.classList.contains("keyboard-open")).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("800px");
  });

  it("absorbs a transient viewport expansion while typing (no teardown)", () => {
    start();
    openKeyboard();
    vvHeight = 800;
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(true);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("480px");
    vi.advanceTimersByTime(100);
    openKeyboard();
    settleClose();
    expect(isKeyboardOpen()).toBe(true);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("480px");
  });

  it("closes after the expansion persists for the settle window", () => {
    start();
    openKeyboard();
    vvHeight = 800;
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(true);
    settleClose();
    expect(isKeyboardOpen()).toBe(false);
  });

  it("blurs the session composer when keyboard-open clears", () => {
    const composer = document.createElement("textarea");
    composer.setAttribute("aria-label", "Message");
    const shell = document.createElement("form");
    shell.setAttribute("data-testid", "session-composer");
    shell.appendChild(composer);
    document.body.appendChild(shell);
    composer.focus();
    start();
    openKeyboard();
    expect(composer).toHaveFocus();
    closeKeyboard();
    expect(composer).not.toHaveFocus();
    shell.remove();
  });

  it("does not blur the task terminal when keyboard-open clears", () => {
    const termInput = document.createElement("textarea");
    termInput.className = "xterm-helper-textarea";
    document.body.appendChild(termInput);
    termInput.focus();
    start();
    openKeyboard();
    closeKeyboard();
    expect(termInput).toHaveFocus();
    termInput.remove();
  });

  it("suppresses pinch-zoom gestures and multi-touch page zoom", () => {
    start();
    const gesture = new Event("gesturestart", { cancelable: true });
    const prevent = vi.spyOn(gesture, "preventDefault");
    document.dispatchEvent(gesture);
    expect(prevent).toHaveBeenCalled();
    const pinchMove = touchEvent("touchmove", [], 2);
    document.dispatchEvent(pinchMove);
    expect(pinchMove.defaultPrevented).toBe(true);
    const twoFinger = touchEvent("touchstart", [
      { clientX: 100, clientY: 100 },
      { clientX: 200, clientY: 100 },
    ]);
    document.dispatchEvent(twoFinger);
    expect(twoFinger.defaultPrevented).toBe(true);
    const oneFinger = touchEvent("touchstart", [{ clientX: 100, clientY: 100 }]);
    document.dispatchEvent(oneFinger);
    expect(oneFinger.defaultPrevented).toBe(false);
  });

  it("stops preventing zoom and leaves single-finger touchmove alone after cleanup", () => {
    const dispose = start();
    const scaleOne = touchEvent("touchmove", [], 1);
    document.dispatchEvent(scaleOne);
    expect(scaleOne.defaultPrevented).toBe(false);
    dispose();
    const twoFinger = touchEvent("touchstart", [
      { clientX: 100, clientY: 100 },
      { clientX: 200, clientY: 100 },
    ]);
    document.dispatchEvent(twoFinger);
    expect(twoFinger.defaultPrevented).toBe(false);
    const pinchMove = touchEvent("touchmove", [], 2);
    document.dispatchEvent(pinchMove);
    expect(pinchMove.defaultPrevented).toBe(false);
  });

  it("removes keyboard classes and CSS vars on cleanup", () => {
    const dispose = initViewport();
    vvOffsetTop = 36;
    openKeyboard();
    dispose();
    expect(document.documentElement.classList.contains("keyboard-open")).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--app-top")).toBe("");
  });

  it("no-ops without visualViewport", () => {
    vi.stubGlobal("visualViewport", undefined);
    expect(() => initViewport()()).not.toThrow();
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");
  });

  it("#836 clears keyboard-open on visible visibilitychange when visualViewport already restored", () => {
    start();
    openKeyboard();
    vvHeight = 800;
    setVisibilityState("visible");
    dispatchVisibilityChange();
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("800px");
  });

  it("#836 rebases to layout height on visible visibilitychange when visualViewport stays stale-small", () => {
    vi.stubGlobal("innerHeight", 800);
    start();
    openKeyboard();
    setVisibilityState("visible");
    dispatchVisibilityChange();
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("800px");
    expect(document.documentElement.style.getPropertyValue("--app-top")).toBe("0px");
  });

  it("#836 performs the same foreground resync on pageshow", () => {
    vi.stubGlobal("innerHeight", 800);
    start();
    openKeyboard();
    window.dispatchEvent(new Event("pageshow"));
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("800px");
  });

  it("clears keyboard-open on hidden visibilitychange without waiting for visualViewport", () => {
    start();
    openKeyboard();
    setVisibilityState("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("480px");
  });

  it("stops handling visibilitychange after cleanup", () => {
    const dispose = start();
    openKeyboard();
    dispose();
    document.documentElement.classList.add("keyboard-open");
    document.documentElement.style.setProperty("--app-height", "480px");
    setVisibilityState("visible");
    expect(() => document.dispatchEvent(new Event("visibilitychange"))).not.toThrow();
    expect(document.documentElement.classList.contains("keyboard-open")).toBe(true);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("480px");
  });

  it("#850 init with zero visual height and follow-on resizes", () => {
    vvHeight = 0;
    vi.stubGlobal("innerHeight", 812);
    start();
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("812px");
    expect(document.documentElement.style.getPropertyValue("--app-top")).toBe("0px");
    expect(isKeyboardOpen()).toBe(false);
    vvHeight = 812;
    dispatchVV("resize");
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("812px");
    expect(isKeyboardOpen()).toBe(false);
    vvHeight = 0;
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("812px");

    for (const dispose of disposers) dispose();
    disposers = [];
    vvHeight = 0;
    vi.stubGlobal("innerHeight", 0);
    start();
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--app-top")).toBe("");
  });
});

describe("resetDocumentScroll", () => {
  it("resetDocumentScroll clears scroll owners and the route-scroll container", () => {
    const scrollTo = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
    document.documentElement.scrollTop = 120;
    document.body.scrollTop = 80;
    if (document.scrollingElement) document.scrollingElement.scrollTop = 60;
    const routeScroll = document.createElement("div");
    routeScroll.setAttribute("data-testid", "route-scroll");
    Object.defineProperty(routeScroll, "scrollTop", { configurable: true, writable: true, value: 240 });
    document.body.appendChild(routeScroll);

    resetDocumentScroll();

    expect(scrollTo).toHaveBeenCalledWith(0, 0);
    expect(document.documentElement.scrollTop).toBe(0);
    expect(document.body.scrollTop).toBe(0);
    expect(document.scrollingElement?.scrollTop ?? 0).toBe(0);
    expect(routeScroll.scrollTop).toBe(0);
    routeScroll.remove();

    scrollTo.mockImplementation(() => {
      throw new Error("Not implemented");
    });
    expect(() => resetDocumentScroll()).not.toThrow();
  });
});

describe("isKeyboardOpen", () => {
  it("reflects keyboard-open state across open, hysteresis, and width rebases", () => {
    start();
    expect(isKeyboardOpen()).toBe(false);
    openKeyboard();
    expect(isKeyboardOpen()).toBe(true);

    vvHeight = 680;
    dispatchVV("resize");
    settleClose();
    expect(isKeyboardOpen()).toBe(true);

    vvHeight = 790;
    dispatchVV("resize");
    settleClose();
    expect(isKeyboardOpen()).toBe(false);

    vvHeight = 740;
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(false);
    vvHeight = 560;
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(true);

    vi.stubGlobal("innerWidth", 390);
    closeKeyboard();
    vvHeight = 800;
    dispatchVV("resize");
    vi.stubGlobal("innerWidth", 844);
    vvHeight = 390;
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("390px");
    openKeyboard(200);
    expect(isKeyboardOpen()).toBe(true);
  });
});

describe("initViewport document scroll", () => {
  it("does not snap while open, ignores scroll when closed, clears on close", () => {
    start();
    openKeyboard();
    (window.scrollTo as ReturnType<typeof vi.fn>).mockClear();
    window.dispatchEvent(new Event("scroll"));
    expect(window.scrollTo).not.toHaveBeenCalled();
    closeKeyboard();
    expect(window.scrollTo).toHaveBeenCalledWith(0, 0);
    window.dispatchEvent(new Event("scroll"));
    expect(window.scrollTo).toHaveBeenCalledTimes(1);
    const fresh = initViewport();
    window.dispatchEvent(new Event("scroll"));
    expect(window.scrollTo).toHaveBeenCalledTimes(1);
    fresh();
  });
});

describe("owned session viewport", () => {
  const owned = () => document.documentElement.setAttribute("data-session-viewport", "owned");

  it("clears owned-session height pins, stale bands, and composer blur restores", () => {
    vi.stubGlobal("innerHeight", 800);
    vvHeight = 766;
    owned();
    start();
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");
    dispatchVV("resize");
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");

    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    openKeyboard();
    ta.blur();
    closeKeyboard();
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");
    openKeyboard();
    expect(isKeyboardOpen()).toBe(false);
    ta.remove();

    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      cb(0);
      return 1;
    });
    const form = document.createElement("form");
    form.setAttribute("data-testid", "session-composer");
    const composer = document.createElement("textarea");
    form.appendChild(composer);
    document.body.appendChild(form);
    composer.focus();
    openKeyboard();
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("480px");
    composer.blur();
    document.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");
    form.remove();
  });
});

describe("owned session viewport on the iOS PWA keyboard", () => {
  let composer: HTMLTextAreaElement;
  let shell: HTMLFormElement;
  let frames: FrameRequestCallback[];

  beforeEach(() => {
    frames = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      frames.push(cb);
      return frames.length;
    });
    vi.stubGlobal("innerHeight", 800);
    document.documentElement.setAttribute("data-session-viewport", "owned");
    composer = document.createElement("textarea");
    shell = document.createElement("form");
    shell.setAttribute("data-testid", "session-composer");
    shell.appendChild(composer);
    document.body.appendChild(shell);
  });

  afterEach(() => {
    shell.remove();
  });

  const blurComposer = () => {
    composer.blur();
    document.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
    for (const frame of frames.splice(0)) frame(0);
  };

  it("sets keyboard-open on PWA reopen after close with or without viewport resize", () => {
    start();
    composer.focus();
    vvHeight = 464;
    vi.stubGlobal("innerHeight", 464);
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(true);
    blurComposer();
    expect(isKeyboardOpen()).toBe(false);
    vi.stubGlobal("innerHeight", 800);
    vvHeight = 800;
    dispatchVV("resize");
    composer.focus();
    vvHeight = 464;
    vi.stubGlobal("innerHeight", 464);
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(true);

    blurComposer();
    vi.stubGlobal("innerHeight", 800);
    composer.focus();
    vvHeight = 464;
    vi.stubGlobal("innerHeight", 464);
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(true);
  });

  it("sets keyboard-open on composer focus after pre-focus resize and in steps", () => {
    start();
    vvHeight = 464;
    vi.stubGlobal("innerHeight", 464);
    dispatchVV("resize");
    expect(isKeyboardOpen()).toBe(false);
    composer.focus();
    composer.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
    expect(isKeyboardOpen()).toBe(true);

    composer.focus();
    for (const height of [716, 632, 548, 464]) {
      vvHeight = height;
      dispatchVV("resize");
    }
    expect(isKeyboardOpen()).toBe(true);
  });
});
