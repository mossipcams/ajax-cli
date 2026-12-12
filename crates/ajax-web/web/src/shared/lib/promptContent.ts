import type { LivePromptCapabilities } from "./liveSessionPromptCapabilities";

export type PromptContentBlockWire =
  | {
      type: "resource_link";
      name: string;
      uri: string;
      mimeType?: string;
      title?: string;
      description?: string;
    }
  | {
      type: "image";
      data: string;
      mimeType: string;
    }
  | {
      type: "resource";
      uri: string;
      mimeType?: string;
      text?: string;
      blob?: string;
    };

export type ComposerAttachment = {
  id: string;
  label: string;
  blocks: PromptContentBlockWire[];
};

export const MAX_PROMPT_FRAME_BYTES = 8 * 1024 * 1024;

export const MAX_IMAGE_BLOCKS = 8;

export const ATTACHMENT_TOO_LARGE =
  "That attachment is too large to send even after compression. Remove it or choose a smaller file.";

const PROMPT_FRAME_HEADROOM_BYTES = 4096;

const MAX_IMAGE_DIMENSION = 4096;
const PLACEHOLDER_CLIENT_MESSAGE_ID = "00000000-0000-4000-8000-000000000000";

function readFileAsText(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : "");
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.readAsText(file);
  });
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result !== "string") return reject(new Error("Could not read file"));
      resolve(reader.result);
    };
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.readAsDataURL(file);
  });
}

async function readFileAsBase64(file: File): Promise<string> {
  let binary = "";
  for (const byte of new Uint8Array(await file.arrayBuffer())) binary += String.fromCharCode(byte);
  return btoa(binary);
}

function dataUrlPayload(dataUrl: string): { mimeType: string; data: string } | null {
  const match = /^data:([^;,]+);base64,(.+)$/i.exec(dataUrl);
  if (!match) return null;
  return { mimeType: match[1], data: match[2] };
}

function attachmentId(prefix: string): string {
  return `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
}

export function estimatePromptFrameBytes(
  text: string,
  contentBlocks: PromptContentBlockWire[],
): number {
  const frame = JSON.stringify({
    type: "prompt",
    text: text.trim(),
    clientMessageId: PLACEHOLDER_CLIENT_MESSAGE_ID,
    ...(contentBlocks.length ? { contentBlocks } : {}),
  });
  return new TextEncoder().encode(frame).length;
}

export function promptFrameFits(text: string, contentBlocks: PromptContentBlockWire[]): boolean {
  return estimatePromptFrameBytes(text, contentBlocks) <= MAX_PROMPT_FRAME_BYTES;
}

export function hasPromptContent(
  text: string,
  contentBlocks: PromptContentBlockWire[] = [],
): boolean {
  return text.trim().length > 0 || contentBlocks.length > 0;
}

export function canAttachFiles(caps: LivePromptCapabilities | undefined): boolean {
  return Boolean(caps?.image || caps?.embeddedContext);
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("Could not decode image"));
    img.src = src;
  });
}

async function compressImageElement(
  img: HTMLImageElement,
  maxBase64Chars: number,
): Promise<string | null> {
  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;

  let width = img.naturalWidth || img.width;
  let height = img.naturalHeight || img.height;
  if (!width || !height) return null;

  const scale = Math.min(1, MAX_IMAGE_DIMENSION / Math.max(width, height));
  width = Math.max(1, Math.floor(width * scale));
  height = Math.max(1, Math.floor(height * scale));

  let quality = 0.92;
  for (let attempt = 0; attempt < 20; attempt += 1) {
    canvas.width = width;
    canvas.height = height;
    ctx.drawImage(img, 0, 0, width, height);
    const payload = dataUrlPayload(canvas.toDataURL("image/jpeg", quality));
    if (payload && payload.data.length <= maxBase64Chars) return payload.data;
    if (quality > 0.45) {
      quality -= 0.08;
      continue;
    }
    width = Math.max(1, Math.floor(width * 0.75));
    height = Math.max(1, Math.floor(height * 0.75));
    quality = 0.88;
  }
  return null;
}

async function recompressImageBlock(
  block: Extract<PromptContentBlockWire, { type: "image" }>,
  maxBase64Chars: number,
): Promise<Extract<PromptContentBlockWire, { type: "image" }> | null> {
  if (block.data.length <= maxBase64Chars) return block;
  const bytes = Uint8Array.from(atob(block.data), (byte) => byte.charCodeAt(0));
  const blob = new Blob([bytes], { type: block.mimeType || "image/jpeg" });
  const url = URL.createObjectURL(blob);
  try {
    const img = await loadImage(url).catch(() => null);
    if (!img) return null;
    const data = await compressImageElement(img, maxBase64Chars);
    return data === null ? null : { type: "image", data, mimeType: "image/jpeg" };
  } finally {
    URL.revokeObjectURL(url);
  }
}

function maxImageDataLength(text: string, blocks: PromptContentBlockWire[]): number {
  const emptyImage: PromptContentBlockWire = { type: "image", data: "", mimeType: "image/jpeg" };
  const others = blocks.filter((block) => block.type !== "image");
  const overhead = MAX_PROMPT_FRAME_BYTES - PROMPT_FRAME_HEADROOM_BYTES;
  return Math.max(0, overhead - estimatePromptFrameBytes(text, [...others, emptyImage]));
}

export async function fitPromptContentBlocks(
  text: string,
  blocks: PromptContentBlockWire[],
): Promise<{ blocks: PromptContentBlockWire[]; error?: string }> {
  if (blocks.filter((block) => block.type === "image").length > MAX_IMAGE_BLOCKS) {
    return { blocks, error: ATTACHMENT_TOO_LARGE };
  }
  if (promptFrameFits(text, blocks)) return { blocks };

  const maxDataLen = maxImageDataLength(text, blocks);
  const next: PromptContentBlockWire[] = [];
  for (const block of blocks) {
    if (block.type !== "image") {
      next.push(block);
      continue;
    }
    const compressed = await recompressImageBlock(block, maxDataLen);
    if (!compressed) return { blocks, error: ATTACHMENT_TOO_LARGE };
    next.push(compressed);
  }

  if (promptFrameFits(text, next)) return { blocks: next };
  return { blocks, error: ATTACHMENT_TOO_LARGE };
}

export async function attachmentFromFile(
  file: File,
  caps: LivePromptCapabilities | undefined,
): Promise<ComposerAttachment | null> {
  if (!canAttachFiles(caps)) return null;

  const mimeType = file.type || "application/octet-stream";
  const name = file.name.trim() || "attachment";
  const uri = `file:///${encodeURIComponent(name)}`;
  const attached = (prefix: string, block: PromptContentBlockWire) => ({
    id: attachmentId(prefix),
    label: name,
    blocks: [block],
  });

  if (mimeType.startsWith("image/") && caps?.image) {
    const payload = dataUrlPayload(await readFileAsDataUrl(file));
    if (!payload) return null;
    return attached("image", { type: "image", data: payload.data, mimeType: payload.mimeType });
  }
  if (!caps?.embeddedContext) return null;
  if (mimeType.startsWith("text/")) {
    return attached("resource", { type: "resource", uri, mimeType, text: await readFileAsText(file) });
  }
  return attached("resource", {
    type: "resource",
    uri,
    mimeType,
    blob: await readFileAsBase64(file),
  });
}

export function flattenAttachmentBlocks(attachments: ComposerAttachment[]): PromptContentBlockWire[] {
  return attachments.flatMap((attachment) => attachment.blocks);
}

export function attachmentsFromContentBlocks(blocks: PromptContentBlockWire[]): ComposerAttachment[] {
  return blocks.map((block, index) => ({
    id: attachmentId(`restored-${index}`),
    label:
      block.type === "resource_link"
        ? block.name
        : block.type === "image"
          ? "Image"
          : block.uri.split("/").pop() || "Attachment",
    blocks: [block],
  }));
}
