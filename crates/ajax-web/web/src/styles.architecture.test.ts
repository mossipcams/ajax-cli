import { describe, it, expect } from "vitest";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import {
  BASELINE,
  LOCKED_MAJOR_SECTIONS,
  STYLES_MANIFEST_REL,
  STYLES_SOURCE_MODULE_RELS,
  countClassSelectorLines,
  countHasSelectors,
  localStylesheetImports,
  majorCascadeSectionMarkers,
  parseStylesheetGraph,
  readOrderedStylesSource,
  readStylesManifest,
  resolveStylesModuleRel,
  stylesFeatureGroup,
  stylesImportGraph,
  stylesManifestReachCounts,
  stylesheetAtRulesInOrder,
  stylesheetImportStatements,
  totalStylesSourceBytes,
} from "@/shared/lib/styleSources";

const webRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const webSrcRoot = join(webRoot, "src");
const builtAppCssPath = join(webRoot, "dist/app.css");
const manifestImportRows = [
  ['@import "tailwindcss/utilities" layer(utilities);', null],
  ['@import "./styles/foundation.css";', "styles/foundation.css"],
  ['@import "./styles/app-shell.css";', "styles/app-shell.css"],
  ['@import "./styles/settings.css";', "styles/settings.css"],
  ['@import "./styles/chat.css";', "styles/chat.css"],
  ['@import "./styles/task-workspace.css";', "styles/task-workspace.css"],
  ['@import "./styles/app-shell-continuation.css";', "styles/app-shell-continuation.css"],
  ['@import "./styles/task.css";', "styles/task.css"],
  ['@import "./styles/app-shell-layout.css";', "styles/app-shell-layout.css"],
  ['@import "./styles/diff-review.css";', "styles/diff-review.css"],
] as const;
const manifestImportStmts = manifestImportRows.map(([stmt]) => stmt);
const manifestModuleRels = manifestImportRows.flatMap(([, rel]) => (rel ? [rel] : []));

const ERROR_TINT = "rgba(235, 130, 123, 0.14)";

describe("web CSS architecture", () => {
  const cssFilesUnder = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) return cssFilesUnder(path);
      return entry.name.endsWith(".css") ? [path] : [];
    });
  it("locks stylesheet graph, build output, ownership, cascade order, and baseline ledger", () => {
    const manifest = readStylesManifest(webSrcRoot);
    const ordered = readOrderedStylesSource(webSrcRoot);
    const imports = stylesheetImportStatements(manifest);
    const graph = parseStylesheetGraph({
      appHtml: readFileSync(join(webRoot, "app.html"), "utf8"),
      mainTsx: readFileSync(join(webSrcRoot, "app/main.tsx"), "utf8"),
      viteConfig: readFileSync(join(webRoot, "vite.config.mts"), "utf8"),
      stylesSource: manifest,
    });
    expect(graph.entryHtml).toBe("app.html");
    expect(graph.jsEntries).toEqual(["/src/app/main.tsx"]);
    expect(graph.cssEntries).toEqual(["../styles.css"]);
    expect(graph.cssImports).toEqual(manifestImportStmts);
    expect(graph.cssSourceModules).toEqual([...STYLES_SOURCE_MODULE_RELS]);
    expect(graph.viteCssCodeSplitDisabled).toBe(true);
    expect(graph.viteCssAssetName).toBe("app.css");
    expect(cssFilesUnder(webSrcRoot).sort()).toEqual(
      [...STYLES_SOURCE_MODULE_RELS].map((rel) => join(webSrcRoot, rel)).sort(),
    );
    const vite = readFileSync(join(webRoot, "vite.config.mts"), "utf8");
    expect(vite).toMatch(/cssCodeSplit:\s*false/);
    expect(vite).toMatch(/if \(name\.endsWith\("\.css"\)\) return "app\.css"/);
    const html = readFileSync(join(webRoot, "app.html"), "utf8");
    expect(html).not.toMatch(/<link[^>]*rel="stylesheet"/);
    expect(html).toContain('src="/src/app/main.tsx"');
    expect(existsSync(builtAppCssPath)).toBe(true);
    expect(readdirSync(join(webRoot, "dist")).filter((name) => name.endsWith(".css"))).toEqual([
      "app.css",
    ]);
    const builtCss = readFileSync(builtAppCssPath, "utf8");
    expect(statSync(builtAppCssPath).size).toBe(BASELINE.builtAppCssBytes);
    expect(builtCss).toContain(".app-shell");
    expect(builtCss).toContain("@layer utilities");
    const reach = stylesManifestReachCounts(webSrcRoot);
    for (const moduleRel of STYLES_SOURCE_MODULE_RELS) {
      expect(reach.get(moduleRel)).toBe(1);
    }
    expect(reach.size).toBe(STYLES_SOURCE_MODULE_RELS.length);
    expect(
      localStylesheetImports(manifest).map((importPath) =>
        resolveStylesModuleRel("styles.css", importPath),
      ),
    ).toEqual(manifestModuleRels);
    const violations: string[] = [];
    for (const [moduleRel, moduleImports] of stylesImportGraph(webSrcRoot)) {
      if (moduleRel === "styles.css") continue;
      const owner = stylesFeatureGroup(moduleRel);
      for (const importRel of moduleImports) {
        const importOwner = stylesFeatureGroup(importRel);
        if (importOwner !== owner) {
          violations.push(`${moduleRel} -> ${importRel} (${owner} -> ${importOwner})`);
        }
      }
    }
    expect(violations).toEqual([]);
    const rootIndex = ordered.indexOf(":root");
    const themeIndex = ordered.indexOf("@theme inline");
    expect(imports).toEqual(manifestImportStmts);
    expect(ordered.indexOf(imports[0])).toBeLessThan(rootIndex);
    expect(themeIndex).toBeGreaterThan(rootIndex);
    expect(ordered.lastIndexOf("@theme inline")).toBe(themeIndex);
    const markers = majorCascadeSectionMarkers(ordered);
    expect(markers).toEqual([...LOCKED_MAJOR_SECTIONS]);
    const resultPanel = ordered.indexOf("/* RESULT PANEL");
    const settingsView = ordered.indexOf("/* SETTINGS VIEW");
    const sessionChat = ordered.indexOf("/* SESSION ORCHESTRATION CHAT");
    expect(resultPanel).toBeGreaterThan(-1);
    expect(settingsView).toBeGreaterThan(resultPanel);
    expect(sessionChat).toBeGreaterThan(settingsView);
    expect(markers.at(-1)).toBe("TAILWIND THEME");
    expect(stylesheetAtRulesInOrder(ordered).at(-1)).toBe("@theme inline");
    expect(ordered.trimEnd().endsWith("}")).toBe(true);
    expect(manifest).toMatch(
      /^\/\* Ajax Cockpit — global stylesheet[\s\S]*@import "tailwindcss\/utilities" layer\(utilities\);/,
    );
    expect(ordered).toMatch(
      /@theme inline \{\n {2}--color-paper: var\(--paper\);[\s\S]*--color-ok: var\(--ok\);\n\}\s*$/,
    );
    const withoutOwnedContent = manifest
      .replace(/^\/\* Ajax Cockpit[\s\S]*?\*\/\s*/m, "")
      .replace(/^@import[^\n]+\n/gm, "")
      .replace(/\/\* TAILWIND THEME[\s\S]*?@theme inline \{[\s\S]*\}\s*$/, "")
      .trim();
    expect(withoutOwnedContent).toBe("");
    expect(manifest).toContain("@theme inline");
    const aggregators = new Set([
      STYLES_MANIFEST_REL,
      "styles/chat.css",
      "styles/task-workspace.css",
      "styles/app-shell-continuation.css",
      "styles/task.css",
      "styles/app-shell-layout.css",
    ]);
    expect(
      STYLES_SOURCE_MODULE_RELS.filter((moduleRel) => {
        if (aggregators.has(moduleRel)) return false;
        return localStylesheetImports(readFileSync(join(webSrcRoot, moduleRel), "utf8")).length > 0;
      }),
    ).toEqual([]);
    expect({
      sourceStylesCssBytes: totalStylesSourceBytes(webSrcRoot),
      builtAppCssBytes: statSync(builtAppCssPath).size,
      builtAppCssGzipBytes: gzipSync(readFileSync(builtAppCssPath)).byteLength,
      classSelectorLines: countClassSelectorLines(ordered),
      hasSelectors: countHasSelectors(ordered),
      stylesCssDirectTestReaders: 0,
    }).toEqual({
      sourceStylesCssBytes: BASELINE.sourceStylesCssBytes,
      builtAppCssBytes: BASELINE.builtAppCssBytes,
      builtAppCssGzipBytes: BASELINE.builtAppCssGzipBytes,
      classSelectorLines: BASELINE.classSelectorLines,
      hasSelectors: BASELINE.hasSelectors,
      stylesCssDirectTestReaders: 0,
    });
  });

  it("keeps ResultPanel error tint, raised paper, and centred toast-rise (#1602, #1612)", () => {
    const css = readOrderedStylesSource(webSrcRoot);
    const errorBlock = css.match(/\.result-panel\.is-error\s*\{([^}]*)\}/)?.[1] ?? "";
    const background = errorBlock.match(/background:\s*([^;]+);/)?.[1] ?? "";
    expect(background).toContain("var(--paper-raised)");
    expect(background).toContain(ERROR_TINT);
    const panelBlock = css.match(/\.result-panel\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(panelBlock).toContain("animation: toast-rise");
    const keyframes = css.match(/@keyframes toast-rise\s*\{([\s\S]*?)\}\s*\}/)?.[1] ?? "";
    expect(keyframes).toContain("translate(-50%, 8px)");
    expect(keyframes).toContain("translate(-50%, 0)");
  });

  it("pins typescript-7 and wires web:check, web:lint, and verify", () => {
    const pkgRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../package.json");
    const pkg = JSON.parse(readFileSync(pkgRoot, "utf8")) as {
      scripts?: Record<string, string>;
      devDependencies?: Record<string, string>;
    };
    const webCheck = pkg.scripts?.["web:check"] ?? "";
    expect(webCheck, "web:check must exist").toBeTypeOf("string");
    expect(webCheck.length, "web:check must not be empty").toBeGreaterThan(0);
    expect(
      webCheck.includes("node_modules/typescript-7/bin/tsc"),
      `web:check must invoke the typescript-7 alias binary; got: ${webCheck}`,
    ).toBe(true);
    expect(
      /^\s*tsc\b/.test(webCheck),
      `web:check must not invoke a bare hoisted \`tsc\` (would resolve to TS 5); got: ${webCheck}`,
    ).toBe(false);
    const alias = pkg.devDependencies?.["typescript-7"];
    expect(alias, "devDependencies.typescript-7 must exist").toBeTypeOf("string");
    expect(
      /^npm:typescript@7\./.test(alias as string),
      `typescript-7 must be an npm:typescript@ alias pinned to a 7.x version; got: ${alias}`,
    ).toBe(true);
    const webLint = pkg.scripts?.["web:lint"] ?? "";
    expect(webLint, "web:lint must exist").toBeTypeOf("string");
    expect(/\beslint\b/.test(webLint), `web:lint must invoke eslint; got: ${webLint}`).toBe(true);
    const verify = pkg.scripts?.["verify"] ?? "";
    expect(verify, "verify must exist").toBeTypeOf("string");
    expect(
      verify.includes("npm run web:lint"),
      `verify must include \`npm run web:lint\`; got: ${verify}`,
    ).toBe(true);
  });
});