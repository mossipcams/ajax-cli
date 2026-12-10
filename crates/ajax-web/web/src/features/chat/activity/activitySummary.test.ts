import { describe, it, expect } from "vitest";
import type { ConversationItem, ToolCall } from "../session/public";
import { activitySummary } from "./activitySummary";
import { currentOperation } from "./currentOperation";

const tool = (
  id: string,
  kind: ToolCall["kind"],
  title: string,
  locations: string[] = [],
  status: ToolCall["status"] = "completed",
): ConversationItem => ({
  kind: "tool",
  id,
  call: { callId: id, title, kind, status, locations, content: [] },
});

describe("activitySummary", () => {
  it.each([
    {
      name: "names read, edit, and execute work separately",
      items: [tool("r1", "read", "Read", ["/a"]), tool("e1", "edit", "Edit", ["/b"]), tool("x1", "execute", "Run")],
      expected: "Read 1 file · edited 1 file · ran 1 command",
    },
    {
      name: "counts searches and other tools alongside reads and commands",
      items: [
        tool("r1", "read", "Read File", ["/a"]),
        tool("s1", "search", "Search files", ["auth"]),
        tool("m1", "fetch", "MCP: tool", ["gitnexus_query"]),
        tool("x1", "execute", "cargo test"),
      ],
      expected: "Read 1 file · searched 1 query · ran 1 command · used 1 tool",
    },
  ])("$name", ({ items, expected }) => {
    expect(activitySummary(items)).toBe(expected);
  });
});

describe("currentOperation", () => {
  it("prefers the in-flight tool call", () => {
    expect(
      currentOperation([tool("e1", "execute", "cargo test", [], "in_progress")]),
    ).toBe("Running cargo test…");
  });
});