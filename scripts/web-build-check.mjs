#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { readFileSync, existsSync, writeFileSync, readdirSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const distDir = join(repoRoot, "crates/ajax-web/web/dist");
const failures = [];

export function normalizeDistBlankLines(contents) {
  return contents.replace(/^[ \t]+$/gm, "");
}

export function shouldNormalizeDistAsset(name) {
  return (
    name === "app.js" ||
    name === "app.css" ||
    name === "index.html" ||
    name === "terminal.js"
  );
}

export function reconcileDistContents(rebuilt, head) {
  const normalizedRebuilt = normalizeDistBlankLines(rebuilt);
  const normalizedHead = normalizeDistBlankLines(head);
  if (normalizedRebuilt === normalizedHead) {
    return head;
  }
  return normalizedRebuilt;
}

function readHeadDistAsset(name) {
  const gitPath = `crates/ajax-web/web/dist/${name}`;
  try {
    return execFileSync("git", ["show", `HEAD:${gitPath}`], {
      cwd: repoRoot,
      encoding: "utf8",
    });
  } catch {
    return null;
  }
}

function check(condition, message) {
  if (!condition) failures.push(message);
}

function runWebBuildCheck() {
execFileSync("npm", ["run", "web:build"], { cwd: repoRoot, stdio: "inherit" });

for (const name of ["index.html", "app.js", "app.css", "terminal.js"]) {
  const assetPath = join(distDir, name);
  if (!existsSync(assetPath)) continue;
  if (!shouldNormalizeDistAsset(name)) continue;
  const rebuilt = readFileSync(assetPath, "utf8");
  const head = readHeadDistAsset(name);
  if (head === null) continue;
  const reconciled = reconcileDistContents(rebuilt, head);
  if (rebuilt !== reconciled) writeFileSync(assetPath, reconciled);
}

for (const name of ["index.html", "app.js", "app.css", "terminal.js"]) {
  check(existsSync(join(distDir, name)), `missing dist/${name}`);
}

const jsFiles = existsSync(distDir)
  ? readdirSync(distDir).filter((name) => name.endsWith(".js")).sort()
  : [];
check(
  jsFiles.length === 2 && jsFiles[0] === "app.js" && jsFiles[1] === "terminal.js",
  `expected exactly dist/app.js + dist/terminal.js, found ${jsFiles.join(", ") || "none"}`,
);

check(!existsSync(join(distDir, "ghostty-vt.wasm")), "stale dist/ghostty-vt.wasm must not be emitted");

if (existsSync(join(distDir, "index.html"))) {
  const html = readFileSync(join(distDir, "index.html"), "utf8");
  check(
    html.includes("__AJAX_APP_VERSION__"),
    "built index.html dropped the __AJAX_APP_VERSION__ placeholder",
  );
  check(
    html.includes('<link rel="manifest" href="/manifest.webmanifest">'),
    "built index.html must advertise the web manifest at /manifest.webmanifest",
  );
  check(existsSync(join(distDir, "manifest.webmanifest")), "missing dist/manifest.webmanifest");
  check(!existsSync(join(distDir, "sw.js")), "dist must not ship a service worker");
  check(
    html.includes('<link rel="apple-touch-icon" href="/icons/apple-touch-icon.png">'),
    "built index.html must advertise the apple-touch-icon at /icons/apple-touch-icon.png",
  );
  check(
    existsSync(join(distDir, "icons", "apple-touch-icon.png")),
    "missing dist/icons/apple-touch-icon.png",
  );
  check(
    !html.includes('href="/terminal.js"') && !html.includes('src="/terminal.js"'),
    "built index.html must not preload or synchronously load terminal.js (lazy import only)",
  );
  const scripts = html.match(/<script[^>]*(?<![a-z-])src=/g) ?? [];
  check(scripts.length === 1, `expected one local script, found ${scripts.length}`);
  const styles = html.match(/<link[^>]*rel="stylesheet"/g) ?? [];
  check(styles.length === 1, `expected one local stylesheet, found ${styles.length}`);
}

if (failures.length) {
  console.error("web build check failed:");
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("web build check passed: deterministic shell with version placeholder.");
}

const isMain =
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href &&
  !process.env.NODE_TEST_CONTEXT;

if (isMain) {
  runWebBuildCheck();
}
