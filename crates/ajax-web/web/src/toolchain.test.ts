import { describe, it, expect } from "vitest";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

describe("web toolchain wiring", () => {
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