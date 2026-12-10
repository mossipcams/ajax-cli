import { describe, it, expect } from "vitest";
import {
  cleanTitle,
  CONTENT_PREVIEW_LINES,
  diffLines,
  formatElapsed,
  middleSplit,
  OPERATION_VERBS,
  OPERATION_VERBS_PAST,
  shortPath,
  textPreview,
  toolMark,
  toolRowLabel,
  toolRowTarget,
  toolStatusNote,
  toolTarget,
} from "./presentation";

describe("diffLines", () => {
  it.each([
    {
      name: "shows only the changed span, with context, out of a whole file",
      before: ["a", "b", "c", "d", "OLD", "e", "f", "g"].join("\n"),
      after: ["a", "b", "c", "d", "NEW", "e", "f", "g"].join("\n"),
      expected: [
        { sign: " ", text: "c" },
        { sign: " ", text: "d" },
        { sign: "-", text: "OLD" },
        { sign: "+", text: "NEW" },
        { sign: " ", text: "e" },
        { sign: " ", text: "f" },
      ],
    },
    { name: "renders a new file as pure addition", before: "", after: "fn main() {}", expected: [{ sign: "+", text: "fn main() {}" }] },
    { name: "renders a deletion with no replacement", before: "gone", after: "", expected: [{ sign: "-", text: "gone" }] },
    { name: "reports no change when the two sides match", before: "same\n", after: "same\n", expected: [] },
  ])("$name", ({ before, after, expected }) => {
    expect(diffLines(before, after)).toEqual(expected);
  });
});

describe("shortPath", () => {
  it.each([
    { path: "/repo/crates/ajax-web/src/lib.rs", expected: "…/src/lib.rs" },
    { path: "src/lib.rs", expected: "src/lib.rs" },
  ])("maps $path", ({ path, expected }) => {
    expect(shortPath(path)).toBe(expected);
  });
});

describe("toolMark", () => {
  it("falls back for a kind the protocol added after us", () => {
    expect(toolMark("edit")).toBe("±");
    expect(toolMark("something_new")).toBe("•");
  });
});

describe("toolTarget", () => {
  it.each([
    { call: { title: "Read File", locations: ["/repo/src/session/snapshot.rs"], callId: "c1" }, expected: "…/session/snapshot.rs" },
    { call: { title: "`cargo test`", locations: [], callId: "c1" }, expected: "cargo test" },
  ])("$expected", ({ call, expected }) => {
    expect(toolTarget(call)).toBe(expected);
  });
});

describe("cleanTitle", () => {
  it("strips the backticks a harness sends around a command", () => {
    expect(cleanTitle("`gh issue list`")).toBe("gh issue list");
  });
});

describe("middleSplit", () => {
  it.each([
    { input: "gh issue list --repo mossipcams/ajax-cli --state open", head: "gh issue list --repo mossipcams/", tail: "ajax-cli --state open" },
    { input: "src/lib.rs", head: "src/lib.rs", tail: "" },
  ])("splits $input", ({ input, head, tail }) => {
    expect(middleSplit(input)).toEqual([head, tail]);
    expect(`${head}${tail}`).toBe(input);
  });

  it("breaks at a token boundary so commands stay readable", () => {
    const command = "cargo nextest run -p ajax-gateway --test gateway::";
    const [head, tail] = middleSplit(command);
    expect(head + tail).toBe(command);
    expect(head.endsWith("…")).toBe(false);
    expect(tail).not.toMatch(/^ures/);
    expect(head).not.toMatch(/-p…$/);
  });
});

describe("toolRowLabel", () => {
  const call = (overrides: Record<string, unknown>) => ({
    kind: "read" as const,
    title: "Read File",
    locations: [] as string[],
    callId: "c1",
    ...overrides,
  });

  it.each([
  {
    name: "names a search with no location as the verb alone",
    input: call({ kind: "search", title: "Search files" }),
    expected: "Searched",
  },
  {
    name: "#1090 does not duplicate generic Read File into Read Read File",
    input: call({ kind: "read", title: "Read File" }),
    expected: "Read",
  },
  {
    name: "#1090 reads path as Read serve.rs when location is present",
    input: call({ kind: "read", title: "Read File", locations: ["/repo/crates/gateway/src/serve.rs"] }),
    expected: "Read serve.rs",
  },
  {
    name: "#1090 does not duplicate generic Edit File into Edited Edit File",
    input: call({ kind: "edit", title: "Edit File" }),
    expected: "Edited",
  },
  {
    name: "#1090 shortens execute titles to the first line or clause",
    input: call({
      kind: "execute",
      title: `python -c "print('x')" && cargo test\nmore output`,
    }),
    expected: 'Ran python -c "print(\'x\')"',
  },
  {
    name: "does not render Used MCP: tool for a generic MCP title",
    input: call({ kind: "fetch", title: "MCP: tool" }),
    expected: "Fetched",
  },
  {
    name: "names a real MCP tool from its location verb-first",
    input: call({ kind: "fetch", title: "MCP: tool", locations: ["gitnexus_query"] }),
    expected: "Fetched gitnexus_query",
  },
  {
    name: "names a real MCP tool from its title when the harness sends one",
    input: call({ kind: "fetch", title: "MCP: gitnexus_query" }),
    expected: "Fetched gitnexus_query",
  },
  ])("$name", ({ input, expected }) => {
    expect(toolRowLabel(input)).toBe(expected);
  });

  it("never gives the same label to read and edit of one path", () => {
    const base = { title: "Touch file", locations: ["/repo/src/serve.rs"], callId: "c1" };
    expect(toolRowLabel({ ...base, kind: "read" })).not.toBe(toolRowLabel({ ...base, kind: "edit" }));
  });

  it("keeps the live and settled verb maps aligned on kinds", () => {
    expect(Object.keys(OPERATION_VERBS).sort()).toEqual(Object.keys(OPERATION_VERBS_PAST).sort());
  });
});

describe("toolRowTarget", () => {
  it("uses the command when there is no path", () => {
    expect(
      toolRowTarget({
        kind: "execute",
        title: "`cargo nextest run`",
        locations: [],
        callId: "c1",
      }),
    ).toBe("cargo nextest run");
  });
});

describe("textPreview", () => {
  const lines = Array.from({ length: CONTENT_PREVIEW_LINES + 2 }, (_, i) => `row-${i + 1}`).join("\n");

  it("shows the first lines by default", () => {
    const { preview, hiddenLines } = textPreview(lines, CONTENT_PREVIEW_LINES, false);
    expect(preview.startsWith("row-1")).toBe(true);
    expect(preview).not.toContain(`row-${CONTENT_PREVIEW_LINES + 2}`);
    expect(hiddenLines).toBe(2);
  });

  it("shows the last lines for a failure", () => {
    const { preview, hiddenLines } = textPreview(lines, CONTENT_PREVIEW_LINES, true);
    expect(preview.endsWith(`row-${CONTENT_PREVIEW_LINES + 2}`)).toBe(true);
    expect(preview).not.toContain("row-1\n");
    expect(preview.startsWith("row-1")).toBe(false);
    expect(hiddenLines).toBe(2);
  });
});

describe("formatElapsed", () => {
  it.each([
    { ms: 0, expected: null },
    { ms: undefined, expected: null },
    { ms: 4_200, expected: "4s" },
    { ms: 130_000, expected: "2m 10s" },
    { ms: 3_720_000, expected: "1h 2m" },
  ])("formatElapsed($ms) -> $expected", ({ ms, expected }) => {
    expect(formatElapsed(ms)).toBe(expected);
  });
});

describe("toolStatusNote", () => {
  it.each([
    { status: "completed" as const, expected: null },
    { status: "failed" as const, expected: "failed" },
    { status: "in_progress" as const, expected: "running" },
  ])("$status -> $expected", ({ status, expected }) => {
    expect(toolStatusNote(status)).toBe(expected);
  });
});