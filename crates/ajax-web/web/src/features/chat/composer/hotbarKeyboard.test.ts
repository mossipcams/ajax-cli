import { describe, it, expect, vi } from "vitest";
import {
  attachComposerHotbarKeyboardRetention,
  preventComposerHotbarFocusSteal,
  retainComposerKeyboardOnHotbarCapture,
} from "./hotbarKeyboard";

function touch(html: string, sel: string) {
  document.body.innerHTML = html;
  const el = document.querySelector(sel)!;
  const event = new Event("touchstart", { cancelable: true, bubbles: true });
  Object.defineProperty(event, "target", { value: el, configurable: true });
  return { el, event, preventDefault: vi.spyOn(event, "preventDefault") };
}

describe("hotbarKeyboard", () => {
  it("retains keyboard on dead-space capture but not on buttons, and registers listeners", () => {
    const gap = touch('<div data-testid="session-composer-hotbar"><span class="gap"></span></div>', ".gap");
    retainComposerKeyboardOnHotbarCapture(gap.event);
    expect(gap.preventDefault).toHaveBeenCalledOnce();
    const button = touch('<div data-testid="session-composer-hotbar"><button type="button">Send</button></div>', "button");
    retainComposerKeyboardOnHotbarCapture(button.event);
    expect(button.preventDefault).not.toHaveBeenCalled();
    const hotbar = document.querySelector("[data-testid='session-composer-hotbar']") as HTMLElement;
    const addSpy = vi.spyOn(hotbar, "addEventListener");
    const detach = attachComposerHotbarKeyboardRetention(hotbar);
    expect(addSpy).toHaveBeenCalledWith("touchstart", expect.any(Function), { capture: true, passive: false });
    expect(addSpy).toHaveBeenCalledWith("pointerdown", expect.any(Function), { capture: true, passive: false });
    const dispatched = touch('<div data-testid="session-composer-hotbar"><span class="gap"></span></div>', ".gap");
    Object.defineProperty(dispatched.event, "target", { value: gap.el, configurable: true });
    hotbar.dispatchEvent(dispatched.event);
    expect(dispatched.preventDefault).toHaveBeenCalledOnce();
    detach();
    const steal = { preventDefault: vi.fn() } as unknown as Parameters<typeof preventComposerHotbarFocusSteal>[0];
    preventComposerHotbarFocusSteal(steal);
    expect(steal.preventDefault).toHaveBeenCalledOnce();
  });
});