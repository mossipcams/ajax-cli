import { describe, it, expect } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const here = dirname(fileURLToPath(import.meta.url));
const css = readFileSync(join(here, "styles/app-shell/shell-layout.css"), "utf8");

function ruleBody(selector: RegExp): string {
  return css.match(selector)?.[1] ?? "";
}

describe("pull-to-refresh spinner visibility (#1837)", () => {
  it("hides the spinner at rest unless the indicator is pulling or armed", () => {
    const base = ruleBody(/(?:^|\n)\.pull-spinner\s*\{([^}]*)\}/);
    expect(base).not.toBe("");
    expect(base).toMatch(/opacity:\s*0\s*;/);
    expect(base).not.toMatch(/opacity:\s*0\.5\s*;/);

    const pulling = ruleBody(/\.pull-indicator\.is-pulling\s+\.pull-spinner\s*\{([^}]*)\}/);
    expect(pulling).not.toBe("");
    expect(pulling).toMatch(/opacity:\s*0\.5\s*;/);

    const armed = ruleBody(/\.pull-indicator\.armed\s+\.pull-spinner\s*\{([^}]*)\}/);
    expect(armed).not.toBe("");
    expect(armed).toMatch(/opacity:\s*1\s*;/);
  });
});
