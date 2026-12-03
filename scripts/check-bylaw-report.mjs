import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { join } from "node:path";

const ALLOWED_DIAGNOSTIC_CODES = new Set([
  "analyzer.unavailable-expansion",
  "analyzer.unresolved-macro",
  "analyzer.unresolved-path",
]);

const root = join(fileURLToPath(import.meta.url), "..", "..");

function runBylaw() {
  try {
    return execFileSync(
      "cargo",
      ["bylaw", "check", "--all-features", "--allow-incomplete", "--format", "json"],
      { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, stdio: ["ignore", "pipe", "pipe"] },
    );
  } catch (error) {
    if (error.stdout && String(error.stdout).trim()) {
      return String(error.stdout);
    }
    const stderr = error.stderr ? String(error.stderr) : "";
    return { failure: `cargo bylaw check failed: ${stderr || error.message}` };
  }
}

const output = runBylaw();
if (output.failure) {
  console.error(output.failure);
  process.exit(1);
}

let parsed;
try {
  parsed = JSON.parse(output);
} catch (error) {
  console.error(`cargo bylaw check did not produce JSON: ${error.message}`);
  process.exit(1);
}

if (parsed?.error) {
  console.error(`cargo bylaw check reported an error: ${JSON.stringify(parsed.error)}`);
  process.exit(1);
}

const report = parsed?.report;
if (!report || typeof report !== "object") {
  console.error("cargo bylaw report is missing a top-level `report` object.");
  process.exit(1);
}

const problems = [];
const ruleResults = Array.isArray(report.rule_results) ? report.rule_results : [];
const diagnostics = Array.isArray(report.analysis_diagnostics)
  ? report.analysis_diagnostics
  : [];

if (ruleResults.length === 0) {
  problems.push("report.rule_results is empty.");
}

for (const result of ruleResults) {
  const violations = Array.isArray(result?.violations) ? result.violations : [];
  for (const violation of violations) {
    const evidenceList = Array.isArray(violation?.evidence) ? violation.evidence : [];
    if (evidenceList.length === 0) {
      problems.push(`${result.rule_id}: ${violation?.message ?? "violation"}`);
      continue;
    }
    for (const evidence of evidenceList) {
      const span = evidence?.span;
      const file = span?.path ?? "<unknown file>";
      const line = span?.start?.line ?? "?";
      const description = evidence?.description ?? violation?.message ?? "";
      problems.push(
        `${result.rule_id}: ${file}:${line}: ${description}`.trim(),
      );
    }
  }
}

const unexpected = diagnostics.filter((d) => !ALLOWED_DIAGNOSTIC_CODES.has(d?.code));
for (const d of unexpected) {
  problems.push(`unexpected diagnostic code ${d?.code}: ${d?.message ?? ""}`.trim());
}

if (problems.length > 0) {
  for (const problem of problems) {
    console.error(problem);
  }
  process.exit(1);
}

console.log(
  `cargo bylaw: ${ruleResults.length} rules, ${diagnostics.length} analysis diagnostics.`,
);
