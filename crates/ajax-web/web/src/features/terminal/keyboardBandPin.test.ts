import { describe, it, expect } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";

const here = dirname(fileURLToPath(import.meta.url));
const stylesSource = readOrderedStylesSource(join(here, "../.."));
const distCss = readFileSync(join(here, "../../../dist/app.css"), "utf8");

function taskTerminalStylesSection(): string {
  const start = stylesSource.indexOf("/* TaskTerminal");
  const end = stylesSource.indexOf("/* TAILWIND THEME");
  if (start < 0 || end <= start) return "";
  return stylesSource.slice(start, end);
}

function mobileCoarseBlock(): string {
  return stylesSource.match(
    /@media \(max-width: 767px\), \(pointer: coarse\) and \(max-height: 500px\)\s*\{([\s\S]*?)\n\}/,
  )?.[1] ?? "";
}

const HEIGHT_PIN_TOP = /top:\s*var\(--app-top,\s*var\(--app-band-top,\s*0px\)\)/;
const HEIGHT_PIN_HEIGHT =
  /height:\s*var\(--app-height,\s*var\(--app-band-height,\s*100dvh\)\)/;
const HEIGHT_PIN_MAX_HEIGHT =
  /max-height:\s*var\(--app-height,\s*var\(--app-band-height,\s*100dvh\)\)/;
const FORBIDDEN_LVH_BOTTOM =
  /bottom:\s*max\(\s*0px,\s*calc\(\s*100lvh\s*-\s*var\(--app-top/;

function stripCssComments(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

function expectHeightBandPin(ruleBody: string, options: { requireMaxHeight?: boolean } = {}) {
  const body = stripCssComments(ruleBody);
  expect(body).toMatch(/position:\s*fixed/);
  expect(body).toMatch(HEIGHT_PIN_TOP);
  expect(body).toMatch(HEIGHT_PIN_HEIGHT);
  if (options.requireMaxHeight !== false) {
    expect(body).toMatch(HEIGHT_PIN_MAX_HEIGHT);
  }
  expect(body).not.toMatch(FORBIDDEN_LVH_BOTTOM);
  expect(body).not.toMatch(/bottom:\s*max\(/);
  expect(body).not.toMatch(/height:\s*auto/);
  expect(body).not.toMatch(/max-height:\s*none/);
}

describe("keyboard band height pin contract", () => {
  it.each([
    [
      "inline task-detail",
      () => mobileCoarseBlock().match(
        /html\.keyboard-open:not\(\.terminal-expanded\)\s+\.task-detail\s*\{([^}]*)\}/,
      )?.[1] ?? "",
      {},
    ],
    [
      "app-viewport",
      () => stylesSource.match(/html\.keyboard-open\s+\.app-viewport\s*\{([^}]*)\}/)?.[1] ?? "",
      {},
    ],
    [
      "fullscreen layer",
      () => stylesSource.match(/\.fullscreen-layer\s*\{([^}]*)\}/)?.[1] ?? "",
      { requireMaxHeight: false },
    ],
    [
      "expanded terminal panel",
      () => taskTerminalStylesSection().match(
        /html\.terminal-expanded\s+\.terminal-panel\.is-expanded\s*\{([\s\S]*?)\n {2}\}/,
      )?.[1] ?? "",
      {},
    ],
  ] as const)("pins %s with visualViewport height (not 100lvh bottom)", (_label, getRule, opts) => {
    expectHeightBandPin(getRule(), opts);
  });

  it("forbids a nested session-page keyboard-open position:fixed pin (#877)", () => {
    expect(mobileCoarseBlock()).not.toMatch(
      /html\.keyboard-open\s+\.session-page\.session-chat\s*\{[^}]*position:\s*fixed/,
    );
  });

  it("shrinks session-thread with flex 1 1 0% so the column stays inside app-viewport", () => {
    const body = stripCssComments(stylesSource.match(/\.session-thread\s*\{([^}]*)\}/)?.[1] ?? "");
    expect(body).toMatch(/flex:\s*1\s+1\s+0%/);
    expect(body).toMatch(/min-height:\s*0/);
    expect(body).not.toMatch(/flex:\s*1\s+1\s+80%/);
  });

  it("forbids 100lvh bottom band math anywhere in pin surfaces", () => {
    for (const source of [stylesSource, taskTerminalStylesSection()]) {
      expect(stripCssComments(source)).not.toMatch(FORBIDDEN_LVH_BOTTOM);
    }
  });

  it("drops the fullscreen safe-area hotbar pad while the keyboard is open", () => {
    const body = stripCssComments(
      taskTerminalStylesSection().match(
        /html\.keyboard-open\s+\.terminal-panel\.is-expanded\s+\.terminal-keys\s*\{([^}]*)\}/,
      )?.[1] ?? "",
    );
    expect(body).toMatch(/padding-bottom:\s*6px/);
    expect(body).not.toMatch(/env\(safe-area-inset-bottom\)/);
  });

  it("ships the expanded keyboard-open hotbar pad override in dist/app.css", () => {
    expect(distCss).toMatch(
      /html\.keyboard-open\s+\.terminal-panel\.is-expanded[^{]*\.terminal-keys[^{]*\{[^}]*padding-bottom:6px/,
    );
  });

  it("does not ship a nested session keyboard-open position:fixed pin in dist/app.css", () => {
    expect(distCss).not.toMatch(
      /html\.keyboard-open[^{]*\.session-page\.session-chat[^{]*\{[^}]*position:fixed/,
    );
  });

  it("bypasses app-viewport fixed pin when session owns viewport (#877)", () => {
    const body = stripCssComments(
      stylesSource.match(
        /html\[data-session-viewport="owned"\]\.keyboard-open\s+\.app-viewport\s*\{([^}]*)\}/,
      )?.[1] ?? "",
    );
    expect(body).toMatch(/position:\s*static/);
    expect(body).toMatch(/height:\s*auto/);
    expect(body).not.toMatch(/position:\s*fixed/);
  });

  it("closed-keyboard session lock stretches overflow chain to lvh minus home inset (#1034)", () => {
    const css = stripCssComments(stylesSource);
    const sessionBandHeight =
      /calc\(100lvh\s*-\s*env\(safe-area-inset-bottom,\s*0px\)\)/;
    const overflowChainRule =
      css.match(
        /html\[data-session-viewport="owned"\]:not\(\.keyboard-open\),\s*html\[data-session-viewport="owned"\]:not\(\.keyboard-open\) body,\s*html\[data-session-viewport="owned"\]:not\(\.keyboard-open\) #app\s*\{([^}]*)\}/,
      )?.[1] ?? "";
    expect(overflowChainRule).toMatch(new RegExp(`height:\\s*${sessionBandHeight.source}`));
    const appViewportRule =
      css.match(
        /html\[data-session-viewport="owned"\]:not\(\.keyboard-open\) \.app-viewport\s*\{([^}]*)\}/,
      )?.[1] ?? "";
    expect(appViewportRule).toMatch(new RegExp(`--app-band-height:\\s*${sessionBandHeight.source}`));
    expect(appViewportRule).not.toMatch(/100dvh/);
    const sessionRouteScroll =
      css.match(
        /\[data-testid="route-scroll"\]:has\(\[data-outlet="session"\]\)\s*\{([^}]*)\}/,
      )?.[1] ?? "";
    expect(sessionRouteScroll).toMatch(/padding-bottom:\s*0/);
  });
});