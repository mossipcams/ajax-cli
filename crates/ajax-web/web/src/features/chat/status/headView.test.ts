import { describe, it, expect } from "vitest";
import type { ChatSessionView } from "../session/public";
import {
  buildBrowsingRow,
  buildHeadView,
  headState,
  headStateLabel,
  headTone,
  isTaskLevelAttention,
  latestCompletedBrowserFrameId,
  latestInProgressBrowserTool,
} from "./headView";
import type { ConversationItem } from "../session/public";

function session(busy: boolean): ChatSessionView {
  return {
    conversation: [],
    turn: { busy, proseOpen: true },
    permission: { decision: null, resolvedIds: [] },
    elicitation: { decision: null, resolvedIds: [] },
    usage: { context: null },
    model: {},
    revision: 0,
  } as unknown as ChatSessionView;
}

describe("headView", () => {
  describe("headState precedence", () => {
    it("prefers permission decision over agent status", () => {
      expect(
        headState({ requestId: "1", title: "Run?", detail: "" }, null, false, null),
      ).toBe("decision");
    });

    it("prefers elicitation decision over agent status", () => {
      expect(
        headState(null, { requestId: "e1", message: "Pick env", schema: {}, fields: [] }, false, null),
      ).toBe("decision");
    });

    it("prefers a pending decision over a running server task", () => {
      expect(
        headState({ requestId: "1", title: "Run?", detail: "" }, null, false, {
          status: "running",
        }),
      ).toBe("decision");
    });

    it("maps a running server task to working even when the stream is not busy (background work)", () => {
      expect(
        headState(null, null, false, { status: "running", explanation: "Background work running" }),
      ).toBe("working");
    });

    it("maps a running server task to working when the stream is busy", () => {
      expect(headState(null, null, true, { status: "running", explanation: "Agent working" })).toBe(
        "working",
      );
    });

    it("busy stream + idle/done server -> working", () => {
      expect(headState(null, null, true, { status: "idle", explanation: null })).toBe("working");
      expect(headState(null, null, true, { status: "unknown" })).toBe("working");
    });

    it("busy stream + waiting server -> attention", () => {
      expect(headState(null, null, true, { status: "waiting", explanation: "Waiting for approval" })).toBe(
        "attention",
      );
    });

    it("maps unknown and idle server tasks to idle when the stream is not busy", () => {
      expect(headState(null, null, false, { status: "idle" })).toBe("idle");
      expect(headState(null, null, false, { status: "unknown" })).toBe("idle");
    });

    it("maps waiting and error server tasks to attention", () => {
      expect(headState(null, null, false, { status: "waiting" })).toBe("attention");
      expect(headState(null, null, false, { status: "error" })).toBe("attention");
    });

    it("falls back to the stream busy flag when task detail is unavailable", () => {
      expect(headState(null, null, true, null)).toBe("working");
      expect(headState(null, null, false, null)).toBe("idle");
    });
  });

  describe("headStateLabel", () => {
    it("shows Working for working without quiet", () => {
      expect(headStateLabel("working", false)).toBe("Working");
    });

    it("shows No recent activity for quiet working", () => {
      expect(headStateLabel("working", true)).toBe("No recent activity");
    });

    it("shows Ready for idle", () => {
      expect(headStateLabel("idle", false)).toBe("Ready");
    });
  });

  describe("buildHeadView", () => {
    it("carries the running server explanation onto the working head", () => {
      const view = buildHeadView({
        session: session(false),
        taskAttention: { status: "running", explanation: "Background work running" },
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(view.state).toBe("working");
      expect(view.tone).toBe("running");
      expect(view.workingText).toBe("Background work running");
      expect(view.taskAttention).toBeNull();
    });

    it("exposes the stream busy flag on the head view", () => {
      const busy = buildHeadView({
        session: session(true),
        taskAttention: null,
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      const idle = buildHeadView({
        session: session(false),
        taskAttention: { status: "running", explanation: "Background work running" },
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(busy.streamBusy).toBe(true);
      expect(idle.streamBusy).toBe(false);
    });

    it("leaves workingText empty when the running task has no explanation", () => {
      const view = buildHeadView({
        session: session(false),
        taskAttention: { status: "running", explanation: "  " },
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(view.state).toBe("working");
      expect(view.workingText).toBeNull();
    });

    it("shows Working for a busy stream while the loaded task is still idle", () => {
      const view = buildHeadView({
        session: session(true),
        taskAttention: { status: "idle", explanation: null },
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(view.state).toBe("working");
      expect(view.workingText).toBeNull();
    });

    it("uses the stream busy flag when task detail is unavailable", () => {
      const view = buildHeadView({
        session: session(true),
        taskAttention: null,
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(view.state).toBe("working");
      expect(view.workingText).toBeNull();
    });
  });

  describe("headTone", () => {
    it("uses error tone for task attention errors", () => {
      expect(headTone("attention", { status: "error" })).toBe("error");
    });
  });

  describe("isTaskLevelAttention", () => {
    it("is false when an ACP decision owns the head", () => {
      expect(
        isTaskLevelAttention(
          "attention",
          { status: "waiting" },
          { requestId: "1", title: "Run?", detail: "" },
        ),
      ).toBe(false);
    });
  });

  describe("browsing row", () => {
    const navigate = (status: "in_progress" | "completed", content: string): ConversationItem => ({
      kind: "tool",
      id: "t1",
      call: {
        callId: "c1",
        title: "mcp__ajax_browser__browser_navigate",
        kind: "fetch",
        status,
        locations: [],
        content: [{ type: "text", text: content }],
      },
    });

    it("detects the latest in-progress browser tool", () => {
      const items: ConversationItem[] = [
        navigate("completed", "url: https://done.test\nframe: 1"),
        {
          kind: "tool",
          id: "t2",
          call: {
            callId: "c2",
            title: "Read",
            kind: "read",
            status: "in_progress",
            locations: [],
            content: [],
          },
        },
        navigate("in_progress", ""),
      ];
      expect(latestInProgressBrowserTool(items)?.callId).toBe("c1");
    });

    it("returns null when the active tool is not a browser tool", () => {
      const items: ConversationItem[] = [
        {
          kind: "tool",
          id: "t1",
          call: {
            callId: "c1",
            title: "Read",
            kind: "read",
            status: "in_progress",
            locations: [],
            content: [],
          },
        },
      ];
      expect(latestInProgressBrowserTool(items)).toBeNull();
      expect(buildBrowsingRow("web/fix-login", items)).toBeNull();
    });

    it("chooses the latest completed browser frame id, else latest", () => {
      const items: ConversationItem[] = [
        navigate("completed", "url: https://a.test\nframe: 3"),
        {
          kind: "tool",
          id: "t2",
          call: {
            callId: "c2",
            title: "browser_click",
            kind: "fetch",
            status: "completed",
            locations: [],
            content: [{ type: "text", text: "url: https://b.test\nframe: 9" }],
          },
        },
      ];
      expect(latestCompletedBrowserFrameId(items)).toBe(9);
      expect(latestCompletedBrowserFrameId([navigate("in_progress", "")])).toBe("latest");
    });

    it("builds a browsing row while a browser tool is active", () => {
      const items: ConversationItem[] = [
        navigate("completed", "url: https://older.test\nframe: 2"),
        navigate("in_progress", "url: https://active.test"),
      ];
      const row = buildBrowsingRow("web/fix-login", items);
      expect(row).toEqual({
        frameUrl: "/api/tasks/web%2Ffix-login/browser/frames/2",
        label: "Browsing active.test…",
      });
      const view = buildHeadView({
        session: { ...session(false), conversation: items },
        taskAttention: null,
        hasActivity: true,
        activityAgeMs: 0,
        connected: true,
        handle: "web/fix-login",
      });
      expect(view.browsing).toEqual(row);
    });

    it("falls back to the most recent browser url when the active call has no host", () => {
      const items: ConversationItem[] = [
        navigate("completed", "url: https://example.com/docs\ntitle: Docs\nframe: 7"),
        {
          kind: "tool",
          id: "t2",
          call: {
            callId: "c2",
            title: "mcp__ajax_browser__browser_click",
            kind: "fetch",
            status: "in_progress",
            locations: [],
            content: [],
          },
        },
      ];
      const row = buildBrowsingRow("web/fix-login", items);
      expect(row).toEqual({
        frameUrl: "/api/tasks/web%2Ffix-login/browser/frames/7",
        label: "Browsing example.com…",
      });
    });

    it("shows Browsing… when no browser call in the conversation has a url", () => {
      const items: ConversationItem[] = [
        {
          kind: "tool",
          id: "t1",
          call: {
            callId: "c1",
            title: "mcp__ajax_browser__browser_click",
            kind: "fetch",
            status: "in_progress",
            locations: [],
            content: [],
          },
        },
      ];
      expect(buildBrowsingRow("web/fix-login", items)).toEqual({
        frameUrl: "/api/tasks/web%2Ffix-login/browser/frames/latest",
        label: "Browsing…",
      });
    });
  });
});
