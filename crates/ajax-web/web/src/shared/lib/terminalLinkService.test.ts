import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { createTerminalLinkService } from "./terminalLinkService";

vi.mock("./clipboard", () => ({
  copyText: vi.fn().mockResolvedValue(true),
}));

import { copyText } from "./clipboard";

type AnchorRecorder = {
  clickSpy: ReturnType<typeof vi.spyOn>;
  lastAnchor: () => HTMLAnchorElement | null;
  anchorCount: () => number;
};

function spyAnchorClick(): AnchorRecorder {
  let last: HTMLAnchorElement | null = null;
  const appended: HTMLAnchorElement[] = [];

  const clickSpy = vi
    .spyOn(HTMLAnchorElement.prototype, "click")
    .mockImplementation(() => {});

  const originalAppend = document.body.appendChild.bind(document.body);
  vi.spyOn(document.body, "appendChild").mockImplementation((node) => {
    if (node instanceof HTMLAnchorElement) {
      appended.push(node);
      last = node;
    }
    return originalAppend(node as Node);
  });

  const originalRemove = Element.prototype.remove;
  vi.spyOn(Element.prototype, "remove").mockImplementation(function (this: Element) {
    const idx = this instanceof HTMLAnchorElement ? appended.indexOf(this) : -1;
    if (idx >= 0) appended.splice(idx, 1);
    originalRemove.call(this);
  });

  return {
    clickSpy,
    lastAnchor: () => last,
    anchorCount: () => document.body.querySelectorAll("a").length,
  };
}

describe("createTerminalLinkService", () => {
  let open: ReturnType<typeof vi.fn>;
  let initialHref: string;
  let recorder: AnchorRecorder;

  beforeEach(() => {
    open = vi.fn();
    vi.stubGlobal("open", open);
    initialHref = window.location.href;
    recorder = spyAnchorClick();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it.each([
    ["https://example.com/path"],
    ["http://example.com/"],
  ] as const)("onOpen opens %s via blank anchor only", (url) => {
    createTerminalLinkService().onOpen(url);
    expect(recorder.lastAnchor()).not.toBeNull();
    expect(recorder.lastAnchor()!.target).toBe("_blank");
    expect(recorder.lastAnchor()!.rel.split(/\s+/)).toEqual(
      expect.arrayContaining(["noopener", "noreferrer"]),
    );
    expect(recorder.lastAnchor()!.href).toBe(url);
    expect(recorder.clickSpy).toHaveBeenCalledTimes(1);
    expect(open).not.toHaveBeenCalled();
    expect(window.location.href).toBe(initialHref);
    expect(recorder.anchorCount()).toBe(0);
  });

  it.each([
    ["javascript:alert(1)"],
    ["data:text/html,hi"],
    ["file:///tmp"],
    ["not a url"],
    ["https://user:pass@example.com/x"],
    ["https://user@example.com/x"],
  ])("onOpen rejects %s and does not open anything", (badUrl) => {
    createTerminalLinkService().onOpen(badUrl);

    expect(recorder.clickSpy).not.toHaveBeenCalled();
    expect(recorder.lastAnchor()).toBeNull();
    expect(open).not.toHaveBeenCalled();
    expect(window.location.href).toBe(initialHref);
    expect(recorder.anchorCount()).toBe(0);
  });

  it.each([
    [true, true],
    [false, false],
  ] as const)("onCopy returns copy result %#", async (resolved, expected) => {
    vi.mocked(copyText).mockResolvedValue(resolved);
    const copied = await createTerminalLinkService().onCopy("https://example.com");
    expect(copyText).toHaveBeenCalledWith("https://example.com");
    expect(copied).toBe(expected);
  });

  it("handleLinkClick notifies subscribers and does not call window.open", () => {
    const service = createTerminalLinkService();
    const listener = vi.fn();
    service.subscribe(listener);
    const event = { preventDefault: vi.fn(), clientX: 12, clientY: 34 };

    service.handleLinkClick(event, "https://ajax.dev");

    expect(event.preventDefault).toHaveBeenCalled();
    expect(listener).toHaveBeenCalledWith({
      url: "https://ajax.dev",
      clientX: 12,
      clientY: 34,
    });
    expect(open).not.toHaveBeenCalled();
  });

  it("dispose stops further notifications", () => {
    const service = createTerminalLinkService();
    const listener = vi.fn();
    service.subscribe(listener);
    service.dispose();

    service.handleLinkClick({ clientX: 0, clientY: 0 }, "https://example.com");

    expect(listener).not.toHaveBeenCalled();
  });
});