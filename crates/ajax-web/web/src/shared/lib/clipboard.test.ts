import { describe, it, expect, vi, afterEach } from "vitest";
import { copyText, readPasteText } from "./clipboard";

function pasteData(parts: Record<string, string>): DataTransfer {
  const store = new Map<string, string>(Object.entries(parts));
  return {
    getData: (type: string) => store.get(type) ?? "",
    setData: (type: string, value: string) => {
      store.set(type, value);
    },
  } as DataTransfer;
}

describe("readPasteText", () => {
  it.each([
    [{ "text/plain": "https://example.com/c" }, "https://example.com/c"],
    [
      { "text/uri-list": "https://example.com/a", "text/plain": "" },
      "https://example.com/a",
    ],
    [
      { "text/html": '<a href="https://example.com/b">label</a>', "text/plain": "" },
      "https://example.com/b",
    ],
    [
      { "text/html": "<a href=https://example.com/unquoted>label</a>", "text/plain": "" },
      "https://example.com/unquoted",
    ],
    [
      {
        "text/plain": "Click here",
        "text/html": '<a href="https://example.com/d">Click here</a>',
      },
      "https://example.com/d",
    ],
    [{ "text/plain": "https://example.com/c see also" }, "https://example.com/c see also"],
    [{ "text/html": "<b>not a link</b>", "text/plain": "" }, ""],
    [{ text: "https://example.com/text" }, "https://example.com/text"],
  ] as const)("reads paste payload %#", (parts, expected) => {
    expect(readPasteText(pasteData(parts))).toBe(expected);
  });

  it("returns empty string for empty clipboard data", () => {
    expect(readPasteText(pasteData({}))).toBe("");
    expect(readPasteText(null)).toBe("");
  });
});

describe("copyText", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("returns true when clipboard accepts the write", async () => {
    vi.stubGlobal("navigator", {
      clipboard: { writeText: vi.fn().mockResolvedValue(undefined) },
    });

    const ok = await copyText("hello");
    expect(ok).toBe(true);
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith("hello");
  });

  it("returns true via execCommand when clipboard API is unavailable", async () => {
    vi.stubGlobal("navigator", {});
    const execCommand = vi.fn().mockReturnValue(true);
    Object.defineProperty(document, "execCommand", {
      value: execCommand,
      configurable: true,
    });
    const textareasBefore = document.body.querySelectorAll("textarea").length;

    const ok = await copyText("plain-http copy");

    expect(ok).toBe(true);
    expect(execCommand).toHaveBeenCalledWith("copy");
    expect(document.body.querySelectorAll("textarea").length).toBe(textareasBefore);
    Reflect.deleteProperty(document, "execCommand");
  });

  it("returns false when clipboard API is unavailable", async () => {
    vi.stubGlobal("navigator", {});

    const ok = await copyText("hello");
    expect(ok).toBe(false);
  });
});