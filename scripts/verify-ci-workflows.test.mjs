import assert from "node:assert/strict";
import test from "node:test";
import {
  cpSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { verifyWorkflows } from "./verify-ci-workflows.mjs";

const repoRoot = join(import.meta.dirname, "..");

function copyWorkflowFixture(root) {
  mkdirSync(join(root, ".github", "workflows"), { recursive: true });
  cpSync(
    join(repoRoot, ".github", "workflows"),
    join(root, ".github", "workflows"),
    { recursive: true },
  );
  cpSync(join(repoRoot, "package.json"), join(root, "package.json"));
  mkdirSync(join(root, "crates", "ajax-web", "web"), { recursive: true });
  cpSync(
    join(repoRoot, "crates", "ajax-web", "web", "playwright.config.mts"),
    join(root, "crates", "ajax-web", "web", "playwright.config.mts"),
  );
}

test("the real repository passes workflow verification", () => {
  assert.deepEqual(verifyWorkflows(repoRoot), []);
});

test("fails when a workflow references rtk", () => {
  const root = mkdtempSync(join(tmpdir(), "ajax-ci-workflows-"));
  try {
    copyWorkflowFixture(root);
    const ciPath = join(root, ".github", "workflows", "ci.yml");
    writeFileSync(
      ciPath,
      `${readFileSync(ciPath, "utf8")}\n      - run: rtk cargo test\n`,
    );
    const problems = verifyWorkflows(root);
    assert.ok(
      problems.some((problem) => /\brtk\b/i.test(problem)),
      problems.join("\n"),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("fails when a package.json script contains a /Users/ path", () => {
  const root = mkdtempSync(join(tmpdir(), "ajax-ci-workflows-"));
  try {
    copyWorkflowFixture(root);
    const pkgPath = join(root, "package.json");
    const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
    pkg.scripts["bad-local"] = "node /Users/someone/x/script.mjs";
    writeFileSync(pkgPath, `${JSON.stringify(pkg, null, 2)}\n`);
    const problems = verifyWorkflows(root);
    assert.ok(
      problems.some((problem) => /\/Users\//.test(problem)),
      problems.join("\n"),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("fails when release-retry loses the run_attempt limit", () => {
  const root = mkdtempSync(join(tmpdir(), "ajax-ci-workflows-"));
  try {
    copyWorkflowFixture(root);
    const retryPath = join(root, ".github", "workflows", "release-retry.yml");
    writeFileSync(
      retryPath,
      readFileSync(retryPath, "utf8").replace(
        " &&\n      github.event.workflow_run.run_attempt < 5",
        "",
      ),
    );
    const problems = verifyWorkflows(root);
    assert.ok(
      problems.some((problem) => /run_attempt < 5/.test(problem)),
      problems.join("\n"),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("fails when release-retry loses the no-steps guard", () => {
  const root = mkdtempSync(join(tmpdir(), "ajax-ci-workflows-"));
  try {
    copyWorkflowFixture(root);
    const retryPath = join(root, ".github", "workflows", "release-retry.yml");
    writeFileSync(
      retryPath,
      readFileSync(retryPath, "utf8").replace(".steps | length == 0", ".steps | length >= 0"),
    );
    const problems = verifyWorkflows(root);
    assert.ok(
      problems.some((problem) => /ran no steps/.test(problem)),
      problems.join("\n"),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});