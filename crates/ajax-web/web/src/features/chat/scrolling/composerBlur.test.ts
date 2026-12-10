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

function touch(type: string, clientX: number, clientY: number, target?: EventTarget): Event {
  const event = new Event(type, { bubbles: true, cancelable: true });
  const point = { clientX, clientY };
  Object.defineProperty(event, "touches", { value: type === "touchend" || type === "touchcancel" ? [] : [point] });
  Object.defineProperty(event, "changedTouches", { value: [point] });
  if (target) Object.defineProperty(event, "target", { value: target, configurable: true });
  return event;
}

describe("composerBlur", () => {
  it("classifies dismiss targets and toolbar retention", () => {
    document.body.innerHTML = '<div data-testid="session-composer-hotbar"><span class="gap"></span></div>';
    expect(isComposerKeyboardDismissTarget(document.querySelector(".gap")!)).toBe(false);
    document.body.innerHTML = '<main data-testid="session-thread"><p>Hi</p></main>';
    expect(isComposerKeyboardDismissTarget(document.querySelector("p")!)).toBe(true);

    document.body.innerHTML = '<div data-testid="terminal-bottom-controls"><button type="button">Tab</button></div>';
    const root = document.querySelector("[data-testid='terminal-bottom-controls']") as HTMLElement;
    const button = document.querySelector("button")!;
    const btnEvent = new Event("touchstart", { cancelable: true, bubbles: true });
    Object.defineProperty(btnEvent, "target", { value: button, configurable: true });
    const btnSpy = vi.spyOn(btnEvent, "preventDefault");
    retainToolbarKeyboardOnCapture(root, btnEvent);
    expect(btnSpy).not.toHaveBeenCalled();

    document.body.innerHTML = '<div data-testid="terminal-bottom-controls"><span class="gap"></span></div>';
    const gapRoot = document.querySelector("[data-testid='terminal-bottom-controls']") as HTMLElement;
    const gap = document.querySelector(".gap")!;
    const addSpy = vi.spyOn(gapRoot, "addEventListener");
    const detach = attachToolbarKeyboardRetention(gapRoot);
    expect(addSpy).toHaveBeenCalledWith("touchstart", expect.any(Function), { capture: true, passive: false });
    const gapEvent = new Event("touchstart", { cancelable: true, bubbles: true });
    Object.defineProperty(gapEvent, "target", { value: gap, configurable: true });
    const gapSpy = vi.spyOn(gapEvent, "preventDefault");
    gapRoot.dispatchEvent(gapEvent);
    expect(gapSpy).toHaveBeenCalledOnce();
    detach();
  });
});

describe("#1704: composer keyboard dismiss gestures", () => {
  it("blur rules for taps, drags, chrome, and thresholds", () => {
    document.body.innerHTML = '<main data-testid="session-thread"><p>Hi</p></main>';
    const paragraph = document.querySelector("p")!;
    const composer = document.createElement("textarea");
    document.body.appendChild(composer);
    composer.focus();
    const composerRef = createRef<HTMLTextAreaElement>();
    composerRef.current = composer;
    const blur = vi.spyOn(composer, "blur");
    const detach = attachComposerKeyboardDismiss(document.body, composerRef);

    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    expect(blur).not.toHaveBeenCalled();
    paragraph.dispatchEvent(touch("touchend", 100, 200, paragraph));
    expect(blur).toHaveBeenCalledOnce();
    blur.mockClear();

    paragraph.dispatchEvent(touch("touchstart", 100, 100, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 102, 130, paragraph));
    expect(blur).not.toHaveBeenCalled();
    paragraph.dispatchEvent(touch("touchend", 102, 130, paragraph));
    expect(blur).toHaveBeenCalledOnce();
    blur.mockClear();

    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 100, 150, paragraph));
    paragraph.dispatchEvent(touch("touchend", 100, 150, paragraph));
    expect(blur).not.toHaveBeenCalled();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 160, 205, paragraph));
    paragraph.dispatchEvent(touch("touchend", 160, 205, paragraph));
    expect(blur).not.toHaveBeenCalled();

    paragraph.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }));
    expect(blur).toHaveBeenCalledOnce();
    blur.mockClear();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchmove", 100, 150, paragraph));
    paragraph.dispatchEvent(touch("touchend", 100, 150, paragraph));
    paragraph.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }));
    expect(blur).toHaveBeenCalledOnce();
    blur.mockClear();
    paragraph.dispatchEvent(touch("touchstart", 100, 200, paragraph));
    paragraph.dispatchEvent(touch("touchend", 100, 200, paragraph));
    paragraph.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }));
    expect(blur).toHaveBeenCalledOnce();
    detach();

    document.body.innerHTML = '<div data-testid="session-composer-hotbar"><span class="gap"></span></div>';
    const gap = document.querySelector(".gap")!;
    const hotComposer = document.createElement("textarea");
    document.body.appendChild(hotComposer);
    hotComposer.focus();
    const hotRef = createRef<HTMLTextAreaElement>();
    hotRef.current = hotComposer;
    const hotBlur = vi.spyOn(hotComposer, "blur");
    const hotDetach = attachComposerKeyboardDismiss(document.body, hotRef);
    gap.dispatchEvent(touch("touchstart", 50, 50, gap));
    gap.dispatchEvent(touch("touchend", 50, 50, gap));
    expect(hotBlur).not.toHaveBeenCalled();
    hotDetach();

    document.body.innerHTML = '<main data-testid="session-thread"><button type="button">Send</button></main>';
    const btn = document.querySelector("button")!;
    const btnComposer = document.createElement("textarea");
    document.body.appendChild(btnComposer);
    btnComposer.focus();
    const btnRef = createRef<HTMLTextAreaElement>();
    btnRef.current = btnComposer;
    const btnBlur = vi.spyOn(btnComposer, "blur");
    const btnDetach = attachComposerKeyboardDismiss(document.body, btnRef);
    btn.dispatchEvent(touch("touchstart", 10, 10, btn));
    btn.dispatchEvent(touch("touchend", 10, 10, btn));
    expect(btnBlur).not.toHaveBeenCalled();
    btnDetach();

    expect(composerGestureMovedBeyondTap(9, 0)).toBe(false);
    expect(composerGestureMovedBeyondTap(11, 0)).toBe(true);
    expect(composerGestureShouldDismissOnDownwardDrag(0, 24)).toBe(true);
    expect(composerGestureShouldDismissOnDownwardDrag(30, 24)).toBe(false);
    expect(composerGestureShouldDismissOnDownwardDrag(0, 23)).toBe(false);
  });
});