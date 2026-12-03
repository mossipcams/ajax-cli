import { describe, it, expect } from "vitest";
import type { ConversationItem } from "../session/public";
import { activitySummary } from "./activitySummary";
import { currentOperation } from "./currentOperation";

describe("activitySummary", () => {
  it("names read, edit, and execute work separately", () => {
    const items: ConversationItem[] = [
      {
        kind: "tool",
        id: "r1",
        call: {
          callId: "r1",
          title: "Read",
          kind: "read",
          status: "completed",
          locations: ["/a"],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "e1",
        call: {
          callId: "e1",
          title: "Edit",
          kind: "edit",
          status: "completed",
          locations: ["/b"],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "x1",
        call: {
          callId: "x1",
          title: "Run",
          kind: "execute",
          status: "completed",
          locations: [],
          content: [],
        },
      },
    ];
    expect(activitySummary(items)).toBe("Read 1 file · edited 1 file · ran 1 command");
  });

  it("counts browser navigate and fill work separately from generic tools", () => {
    const items: ConversationItem[] = [
      {
        kind: "tool",
        id: "n1",
        call: {
          callId: "n1",
          title: "browser_navigate",
          kind: "fetch",
          status: "completed",
          locations: [],
          content: [{ type: "text", text: "url: https://a.test\nframe: 1" }],
        },
      },
      {
        kind: "tool",
        id: "n2",
        call: {
          callId: "n2",
          title: "mcp__ajax_browser__browser_navigate",
          kind: "fetch",
          status: "completed",
          locations: [],
          content: [{ type: "text", text: "url: https://b.test\nframe: 2" }],
        },
      },
      {
        kind: "tool",
        id: "f1",
        call: {
          callId: "f1",
          title: "browser_fill",
          kind: "fetch",
          status: "completed",
          locations: [],
          content: [{ type: "text", text: "filled\nframe: 3" }],
        },
      },
    ];
    expect(activitySummary(items)).toBe("Visited 2 pages · filled 1 form");
  });

  it("counts click and snapshot browser tools in generic tool count", () => {
    const items: ConversationItem[] = [
      {
        kind: "tool",
        id: "c1",
        call: {
          callId: "c1",
          title: "browser_click",
          kind: "fetch",
          status: "completed",
          locations: [],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "s1",
        call: {
          callId: "s1",
          title: "browser_snapshot",
          kind: "fetch",
          status: "completed",
          locations: [],
          content: [],
        },
      },
    ];
    expect(activitySummary(items)).toBe("Used 2 tools");
  });

  it("mixes browser work with file and command summaries", () => {
    const items: ConversationItem[] = [
      {
        kind: "tool",
        id: "r1",
        call: {
          callId: "r1",
          title: "Read File",
          kind: "read",
          status: "completed",
          locations: ["/a"],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "n1",
        call: {
          callId: "n1",
          title: "browser_navigate",
          kind: "fetch",
          status: "completed",
          locations: [],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "x1",
        call: {
          callId: "x1",
          title: "cargo test",
          kind: "execute",
          status: "completed",
          locations: [],
          content: [],
        },
      },
    ];
    expect(activitySummary(items)).toBe("Read 1 file · ran 1 command · visited 1 page");
  });

  it("counts searches and other tools alongside reads and commands", () => {
    const items: ConversationItem[] = [
      {
        kind: "tool",
        id: "r1",
        call: {
          callId: "r1",
          title: "Read File",
          kind: "read",
          status: "completed",
          locations: ["/a"],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "s1",
        call: {
          callId: "s1",
          title: "Search files",
          kind: "search",
          status: "completed",
          locations: ["auth"],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "m1",
        call: {
          callId: "m1",
          title: "MCP: tool",
          kind: "fetch",
          status: "completed",
          locations: ["gitnexus_query"],
          content: [],
        },
      },
      {
        kind: "tool",
        id: "x1",
        call: {
          callId: "x1",
          title: "cargo test",
          kind: "execute",
          status: "completed",
          locations: [],
          content: [],
        },
      },
    ];
    expect(activitySummary(items)).toBe(
      "Read 1 file · searched 1 query · ran 1 command · used 1 tool",
    );
  });
});

describe("currentOperation", () => {
  it("prefers the in-flight tool call", () => {
    const items: ConversationItem[] = [
      {
        kind: "tool",
        id: "e1",
        call: {
          callId: "e1",
          title: "cargo test",
          kind: "execute",
          status: "in_progress",
          locations: [],
          content: [],
        },
      },
    ];
    expect(currentOperation(items)).toBe("Running cargo test…");
  });
});
