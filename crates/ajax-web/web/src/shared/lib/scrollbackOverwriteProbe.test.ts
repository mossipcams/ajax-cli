import { beforeAll, describe, expect, it } from "vitest";
import { detectCsiEraseInDisplay } from "@/shared/lib/detectCsiEraseInDisplay";
import { Terminal } from "@xterm/xterm";

beforeAll(() => {
  if (!window.matchMedia) {
    window.matchMedia = ((query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addListener() {},
        removeListener() {},
        addEventListener() {},
        removeEventListener() {},
        dispatchEvent: () => false,
      })) as typeof window.matchMedia;
  }
  const noop = () => {};
  const stubCtx: Record<string, unknown> = {
    getImageData: () => ({ data: new Uint8ClampedArray(4) }),
    createImageData: () => ({ data: new Uint8ClampedArray(4) }),
    measureText: () => ({ width: 8 }),
    canvas: document.createElement("canvas"),
  };
  for (const key of [
    "fillRect",
    "clearRect",
    "putImageData",
    "setTransform",
    "drawImage",
    "save",
    "fillText",
    "restore",
    "beginPath",
    "moveTo",
    "lineTo",
    "closePath",
    "stroke",
    "translate",
    "scale",
    "rotate",
    "arc",
    "fill",
    "transform",
    "rect",
    "clip",
  ]) {
    stubCtx[key] = noop;
  }
  (HTMLCanvasElement.prototype as HTMLCanvasElement & {
    getContext: typeof HTMLCanvasElement.prototype.getContext;
  }).getContext = (() => stubCtx) as typeof HTMLCanvasElement.prototype.getContext;
});

function write(term: Terminal, data: string): Promise<void> {
  return new Promise((resolve) => term.write(data, resolve));
}

function lineHas(term: Terminal, needle: string): boolean {
  for (let y = 0; y < term.buffer.active.length; y++) {
    const line = term.buffer.active.getLine(y)?.translateToString(true) ?? "";
    if (line.includes(needle)) return true;
  }
  return false;
}

async function runSeeded(
  run: (term: Terminal) => Promise<void>,
  present: string[],
  absent: string[],
): Promise<void> {
  const host = document.createElement("div");
  host.style.width = "320px";
  host.style.height = "96px";
  document.body.appendChild(host);
  const term = new Terminal({ cols: 40, rows: 6, scrollback: 200, scrollOnEraseInDisplay: true });
  term.open(host);
  let payload = "";
  for (let i = 1; i <= 8; i++) {
    payload += `SEED-${String(i).padStart(2, "0")} unique-marker-line\r\n`;
  }
  await write(term, payload);
  try {
    await run(term);
    for (const needle of present) expect(lineHas(term, needle)).toBe(true);
    for (const needle of absent) expect(lineHas(term, needle)).toBe(false);
  } finally {
    term.dispose();
    host.remove();
  }
}

describe("scrollbackOverwriteProbe", () => {
  it("scrollOnErase bootstrap latch", async () => {
    expect.hasAssertions();
    await runSeeded(
      async (term) => {
        await write(term, "\x1b[H\x1b[2J");
        await write(term, "LIVE-SCREEN row0\r\nLIVE-SCREEN row1\r\n");
      },
      ["SEED-08", "SEED-03", "LIVE-SCREEN"],
      [],
    );
    await runSeeded(
      async (term) => {
        await write(term, "\x1b[H\x1b[2J");
        await write(term, "LIVE-A\r\n");
        term.options.scrollOnEraseInDisplay = false;
        await write(term, "\x1b[H\x1b[2J");
        await write(term, "LIVE-B\r\n");
      },
      ["SEED-08", "LIVE-B"],
      ["LIVE-A"],
    );
    await runSeeded(
      async (term) => {
        term.options.scrollOnEraseInDisplay = false;
        await write(term, "\x1b[H\x1b[2J");
        await write(term, "LIVE-WIPED\r\n");
      },
      ["LIVE-WIPED"],
      ["SEED-08"],
    );
    for (const [carry, chunk, sawErase, expectedCarry] of [
      ["", "\x1b[2J", true, ""],
      ["", "prompt\x1b", false, "\x1b"],
      ["", "\x1bO", false, ""],
    ] as const) {
      const r = detectCsiEraseInDisplay(carry, chunk);
      expect(r.sawErase).toBe(sawErase);
      expect(r.carry).toBe(expectedCarry);
    }
    let r = detectCsiEraseInDisplay("", "\x1b[");
    expect(r.sawErase).toBe(false);
    expect(r.carry).toBe("\x1b[");
    r = detectCsiEraseInDisplay(r.carry, "2J");
    expect(r.sawErase).toBe(true);
    expect(r.carry).toBe("");
    r = detectCsiEraseInDisplay("", "\x1b");
    expect(r.carry).toBe("\x1b");
    r = detectCsiEraseInDisplay(r.carry, "[2J");
    expect(r.sawErase).toBe(true);
    expect(r.carry).toBe("");
    r = detectCsiEraseInDisplay("", "\x1b[" + "9".repeat(32));
    expect(r.sawErase).toBe(false);
    expect(r.carry.length).toBeLessThanOrEqual(16);
  });
});