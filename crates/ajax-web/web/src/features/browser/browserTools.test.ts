import { describe, it, expect } from "vitest";
import {
  browserHost,
  browserHostFromCall,
  browserResultFrameId,
  browserResultUrl,
  browserToolVerb,
  taskBrowserFrameUrl,
} from "./browserTools";

describe("browserToolVerb", () => {
  it.each([
    ["mcp__ajax_browser__browser_navigate", "navigate"],
    ["MCP: browser_click", "click"],
    ["browser_tabs", "tabs"],
    ["ajax_browser.browser_fill", "fill"],
    ["ajax_browser__browser_snapshot", "snapshot"],
    ["bash", null],
    ["MCP: gitnexus_query", null],
  ] as const)("parses %s", (title, verb) => {
    expect(browserToolVerb(title)).toBe(verb);
  });
});

describe("browserResultUrl", () => {
  it("returns the first url line", () => {
    expect(browserResultUrl("title: Example\nurl: https://example.com\nurl: https://other.test")).toBe(
      "https://example.com",
    );
  });

  it("returns null when no url line is present", () => {
    expect(browserResultUrl("snapshot\nframe: 3")).toBeNull();
  });
});

describe("browserResultFrameId", () => {
  it("returns the last frame id", () => {
    expect(browserResultFrameId("frame: 1\nok\nframe: 42")).toBe(42);
  });

  it("returns null when no frame line is present", () => {
    expect(browserResultFrameId("url: https://example.com")).toBeNull();
  });
});

describe("browserHost", () => {
  it("returns the hostname for a valid url", () => {
    expect(browserHost("https://docs.example.com/path")).toBe("docs.example.com");
  });

  it("returns null on parse failure", () => {
    expect(browserHost("not a url")).toBeNull();
  });
});

describe("taskBrowserFrameUrl", () => {
  it("builds the frames endpoint path", () => {
    expect(taskBrowserFrameUrl("web/fix-login", 7)).toBe(
      "/api/tasks/web%2Ffix-login/browser/frames/7",
    );
    expect(taskBrowserFrameUrl("web/fix-login", "latest")).toBe(
      "/api/tasks/web%2Ffix-login/browser/frames/latest",
    );
  });
});

describe("browserHostFromCall", () => {
  it("prefers a completed result url line", () => {
    expect(
      browserHostFromCall({
        callId: "c1",
        title: "browser_navigate",
        kind: "fetch",
        status: "in_progress",
        locations: [],
        content: [{ type: "text", text: "url: https://news.ycombinator.com\ntitle: HN" }],
      }),
    ).toBe("news.ycombinator.com");
  });

  it("falls back to a location when the result has no url line", () => {
    expect(
      browserHostFromCall({
        callId: "c1",
        title: "MCP: browser_navigate",
        kind: "fetch",
        status: "pending",
        locations: ["https://example.org"],
        content: [],
      }),
    ).toBe("example.org");
  });
});