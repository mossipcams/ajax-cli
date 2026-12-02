import { describe, it, expect, vi } from "vitest";
import { createRef } from "react";
import {
  attachComposerKeyboardDismiss,
  attachToolbarKeyboardRetention,
  composerGestureMovedBeyondTap,
  composerGestureShouldDismissOnDownwardDrag,
  isComposerKeyboardDismissTarget,
  retainToolbarKeyboardOnCapture,
} from "./composerBlur";

function touch(
  type: string,
  clientX: number,
  clientY: number,
  target?: EventTarget,
): Event {
  const event = new Event(type, { bubbles: true, cancelable: true });
  const point = { clientX, clientY };
  Object.defineProperty(event, "touches", {
    value: type === "touchend" || type === "touchcancel" ? [] : [point],
  });
  Object.defineProperty(event, "changedTouches", { value: [point] });
  if (target) Object.defineProperty(event, "target", { value: target, configurable: true });
  return event;
}

describe("composerBlur", () => {
  it("treats the composer hotbar as keyboard-dismiss exempt", () => {
    document.body.innerHTML =
      '<div data-testid="session-composer-hotbar"><span class="gap"></span></div>';
    const gap = document.querySelector(".gap")!;
    expect(isComposerKeyboardDismissTarget(gap)).toBe(false);
  });

  it("still dismisses when tapping non-interactive chrome above the hotbar", () => {
    document.body.innerHTML = '<main data-testid="session-thread"><p>Hi</p></main>';
    const paragraph = document.querySelector("p")!;
    expect(isComposerKeyboardDismissTarget(paragraph)).toBe(true);
  });

  it("skips touchstart preventDefault on terminal toolbar buttons so clicks fire", () => {
    document.body.innerHTML =
      '<div data-testid="terminal-bottom-controls"><button type="button">Tab</button></div>';
    const root = document.querySelector("[data-testid='terminal-bottom-controls']") as HTMLElement;
    const button = document.querySelector("button")!;
    const event = new Event("touchstart", { cancelable: true, bubbles: true });
    Object.defineProperty(event, "target", { value: button, configurable: true });
    const preventDefault = vi.spyOn(event, "preventDefault");

    retainToolbarKeyboardOnCapture(root, event);

    expect(preventDefault).not.toHaveBeenCalled();
  });

  it("registers capture-phase toolbar listeners on terminal hotbar chrome", () => {
    document.body.innerHTML =
      '<div data-testid="terminal-bottom-controls"><span class="gap"></span></div>';
    const root = document.querySelector("[data-testid='terminal-bottom-controls']") as HTMLElement;
    const gap = document.querySelector(".gap")!;
    const addSpy = vi.spyOn(root, "addEventListener");

    const detach = attachToolbarKeyboardRetention(root);
    expect(addSpy).toHaveBeenCalledWith("touchstart", expect.any(Function), {
      capture: true,
      passive: false,
    });

    const event = new Event("touchstart", { cancelable: true, bubbles: true });
    Object.defineProperty(event, "target", { value: gap, configurable: true });
    const preventDefault = vi.spyOn(event, "preventDefault");
    root.dispatchEvent(event);
    expect(preventDefault).toHaveBeenCalledOnce();

    detach();
  });
});

describe("#1704: composer keyboard dismiss gestures", () => {
  function setupComposerDismissHarness() {
    document.body.innerHTML = '<main data-testid="session-thread"><p>Hi</p></main>';
    const root = document.body;
    const paragraph = document.querySelector("p")!;
    const composer = document.createElement("textarea");
    document.body.appendChild(composer);
    composer.focus();
    const composerRef = createRef<HTMLTextAreaElement>();
    composerRef.current = composer;
    const blur = vi.spyOn(composer, "blur");
    const detach = attachComposerKeyboardDismiss(root, composerRef);
    return { root, paragraph, composer, blur, detach };
  }

  it("does not blur on touchstart alone", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    expect(blur).not.toHaveBeenCalled();
    detach();
  });

  it("blurs on a tap without movement on a non-interactive area", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchend", 100, 200, paragraph));
    expect(blur).toHaveBeenCalledOnce();
    detach();
  });

  it("does not blur on tap in the composer hotbar dead space", () => {
    document.body.innerHTML =
      '<div data-testid="session-composer-hotbar"><span class="gap"></span></div>';
    const gap = document.querySelector(".gap")!;
    const composer = document.createElement("textarea");
    document.body.appendChild(composer);
    composer.focus();
    const composerRef = createRef<HTMLTextAreaElement>();
    composerRef.current = composer;
    const blur = vi.spyOn(composer, "blur");
    const detach = attachComposerKeyboardDismiss(document.body, composerRef);

    gap.dispatchEvent(touch("touchstart", 50, 50, gap));
    gap.dispatchEvent(touch("touchend", 50, 50, gap));

    expect(blur).not.toHaveBeenCalled();
    detach();
  });

  it("does not blur on a button tap", () => {
    document.body.innerHTML =
      '<main data-testid="session-thread"><button type="button">Send</button></main>';
    const button = document.querySelector("button")!;
    const composer = document.createElement("textarea");
    document.body.appendChild(composer);
    composer.focus();
    const composerRef = createRef<HTMLTextAreaElement>();
    composerRef.current = composer;
    const blur = vi.spyOn(composer, "blur");
    const detach = attachComposerKeyboardDismiss(document.body, composerRef);

    button.dispatchEvent(touch("touchstart", 10, 10, button));
    button.dispatchEvent(touch("touchend", 10, 10, button));

    expect(blur).not.toHaveBeenCalled();
    detach();
  });

  it("does not blur during touchmove on a downward drag past the threshold", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 100, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 102, 130, paragraph));
    expect(blur).not.toHaveBeenCalled();
    detach();
  });

  it("blurs on touchend after a downward drag past the threshold", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 100, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 102, 130, paragraph));
    paragraph.dispatchEvent(touch("touchend", 102, 130, paragraph));
    expect(blur).toHaveBeenCalledOnce();
    detach();
  });

  it("does not blur on an upward drag", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 100, 150, paragraph));
    paragraph.dispatchEvent(touch("touchend", 100, 150, paragraph));
    expect(blur).not.toHaveBeenCalled();
    detach();
  });

  it("does not blur on a sideways scroll", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 160, 205, paragraph));
    paragraph.dispatchEvent(touch("touchend", 160, 205, paragraph));
    expect(blur).not.toHaveBeenCalled();
    detach();
  });

  it("blurs on a mouse click without movement", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(
      new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }),
    );
    expect(blur).toHaveBeenCalledOnce();
    detach();
  });

  it("blurs on a mouse click after a scrolling touch", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 100, 150, paragraph));
    paragraph.dispatchEvent(touch("touchend", 100, 150, paragraph));
    expect(blur).not.toHaveBeenCalled();

    blur.mockClear();
    paragraph.dispatchEvent(
      new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }),
    );
    expect(blur).toHaveBeenCalledOnce();
    detach();
  });

  it("does not double-blur when a synthetic click follows a tap touchend", () => {
    const { paragraph, blur, detach } = setupComposerDismissHarness();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchend", 100, 200, paragraph));
    expect(blur).toHaveBeenCalledOnce();

    paragraph.dispatchEvent(
      new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }),
    );
    expect(blur).toHaveBeenCalledOnce();
    detach();
  });

  it("classifies tap and downward-drag thresholds", () => {
    expect(composerGestureMovedBeyondTap(9, 0)).toBe(false);
    expect(composerGestureMovedBeyondTap(11, 0)).toBe(true);
    expect(composerGestureShouldDismissOnDownwardDrag(0, 24)).toBe(true);
    expect(composerGestureShouldDismissOnDownwardDrag(30, 24)).toBe(false);
    expect(composerGestureShouldDismissOnDownwardDrag(0, 23)).toBe(false);
  });
});