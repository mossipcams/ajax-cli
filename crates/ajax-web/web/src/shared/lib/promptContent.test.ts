import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ATTACHMENT_TOO_LARGE,
  attachmentFromFile,
  estimatePromptFrameBytes,
  fitPromptContentBlocks,
  flattenAttachmentBlocks,
  hasPromptContent,
  MAX_IMAGE_BLOCKS,
  MAX_PROMPT_FRAME_BYTES,
  promptFrameFits,
} from "./promptContent";
import { MAX_FRAME_BYTES } from "@/features/chat/session/transport/contracts";

function stubImageCompression(payloadFor: (quality?: number) => string): void {
  const createElement = Document.prototype.createElement;
  vi.spyOn(document, "createElement").mockImplementation(function (this: Document, tagName: string) {
    const element = createElement.call(this, tagName);
    if (tagName !== "canvas") return element;
    const canvas = element as HTMLCanvasElement;
    canvas.getContext = vi.fn(() => ({ drawImage: vi.fn() })) as unknown as HTMLCanvasElement["getContext"];
    canvas.toDataURL = vi.fn((_type?: string, quality?: number) => {
      return `data:image/jpeg;base64,${payloadFor(quality)}`;
    });
    return canvas;
  });
  vi.spyOn(globalThis, "Image").mockImplementation(function MockImage(this: HTMLImageElement) {
    Object.defineProperty(this, "naturalWidth", { value: 4000 });
    Object.defineProperty(this, "naturalHeight", { value: 3000 });
    setTimeout(() => this.onload?.(new Event("load")), 0);
    return this;
  } as unknown as typeof Image);
}

describe("promptContent", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("limits, attaches, flattens, and fits prompt content", async () => {
    expect(MAX_PROMPT_FRAME_BYTES).toBe(MAX_FRAME_BYTES);
    expect(MAX_PROMPT_FRAME_BYTES).toBe(8 * 1024 * 1024);
    expect(MAX_IMAGE_BLOCKS).toBe(8);
    const imageBlocks = [{ type: "image" as const, data: "aGVsbG8=", mimeType: "image/png" }];
    expect(hasPromptContent("", imageBlocks)).toBe(true);
    expect(hasPromptContent("   ", [])).toBe(false);
    expect(hasPromptContent("", [])).toBe(false);
    const legacyLarge = "A".repeat(300_000);
    expect(legacyLarge.length).toBeGreaterThan(256 * 1024);
    expect(promptFrameFits("hello", [{ type: "image", data: legacyLarge, mimeType: "image/jpeg" }])).toBe(true);
    await expect(
      attachmentFromFile(new File(["hello"], "notes.md", { type: "text/markdown" }), {
        image: false,
        embeddedContext: false,
      }),
    ).resolves.toBeNull();
    expect(
      (await attachmentFromFile(new File(["hello"], "notes.txt", { type: "text/plain" }), {
        embeddedContext: true,
      }))?.blocks[0],
    ).toMatchObject({ type: "resource", text: "hello" });
    expect(
      flattenAttachmentBlocks([
        { id: "a", label: "one", blocks: [{ type: "resource_link", name: "one", uri: "file:///one" }] },
        { id: "b", label: "two", blocks: [{ type: "image", data: "aGVsbG8=", mimeType: "image/png" }] },
      ]),
    ).toHaveLength(2);

    const hugeData = "A".repeat(MAX_PROMPT_FRAME_BYTES);
    const blocks = [{ type: "image" as const, data: hugeData, mimeType: "image/jpeg" }];
    expect(estimatePromptFrameBytes("hello", blocks)).toBeGreaterThan(MAX_PROMPT_FRAME_BYTES);
    stubImageCompression((quality?: number) =>
      "B".repeat(Math.max(512, Math.floor(1200 * (quality ?? 0.92)))),
    );
    let fitted = await fitPromptContentBlocks("hello", blocks);
    expect(fitted.error).toBeUndefined();
    expect(promptFrameFits("hello", fitted.blocks)).toBe(true);

    stubImageCompression(() => "B".repeat(MAX_PROMPT_FRAME_BYTES));
    fitted = await fitPromptContentBlocks("", blocks);
    expect(fitted.error).toBe(ATTACHMENT_TOO_LARGE);
    expect(promptFrameFits("", fitted.blocks)).toBe(false);
  });
});