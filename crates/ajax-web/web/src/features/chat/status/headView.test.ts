import { describe, it, expect } from "vitest";
import type { ChatSessionView } from "../session/public";
import { buildHeadView, headState, headStateLabel, headTone, isTaskLevelAttention } from "./headView";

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

const permission = { requestId: "1", title: "Run?", detail: "" };
const elicitation = { requestId: "e1", message: "Pick env", schema: {}, fields: [] };
const runningTask = { status: "running" as const, explanation: "Background work running" };

describe("headView", () => {
  describe("headState precedence", () => {
    it.each([
      { permission, elicitation: null, busy: false, task: null, expected: "decision" },
      { permission: null, elicitation, busy: false, task: null, expected: "decision" },
      { permission, elicitation: null, busy: false, task: runningTask, expected: "decision" },
      { permission: null, elicitation: null, busy: false, task: runningTask, expected: "working" },
      {
        permission: null,
        elicitation: null,
        busy: true,
        task: { status: "running" as const, explanation: "Agent working" },
        expected: "working",
      },
      { permission: null, elicitation: null, busy: true, task: { status: "idle" as const, explanation: null }, expected: "working" },
      { permission: null, elicitation: null, busy: true, task: { status: "unknown" as const }, expected: "working" },
      {
        permission: null,
        elicitation: null,
        busy: true,
        task: { status: "waiting" as const, explanation: "Waiting for approval" },
        expected: "attention",
      },
      { permission: null, elicitation: null, busy: false, task: { status: "idle" as const }, expected: "idle" },
      { permission: null, elicitation: null, busy: false, task: { status: "unknown" as const }, expected: "idle" },
      { permission: null, elicitation: null, busy: false, task: { status: "waiting" as const }, expected: "attention" },
      { permission: null, elicitation: null, busy: false, task: { status: "error" as const }, expected: "attention" },
      { permission: null, elicitation: null, busy: true, task: null, expected: "working" },
      { permission: null, elicitation: null, busy: false, task: null, expected: "idle" },
    ])("maps head state %#", ({ permission: perm, elicitation: elicit, busy, task, expected }) => {
      expect(headState(perm, elicit, busy, task)).toBe(expected);
    });
  });

  describe("headStateLabel", () => {
    it.each([
      { state: "working" as const, quiet: false, label: "Working" },
      { state: "working" as const, quiet: true, label: "No recent activity" },
      { state: "idle" as const, quiet: false, label: "Ready" },
    ])("$label for $state quiet=$quiet", ({ state, quiet, label }) => {
      expect(headStateLabel(state, quiet)).toBe(label);
    });
  });

  describe("buildHeadView", () => {
    it("carries the running server explanation onto the working head", () => {
      const view = buildHeadView({
        session: session(false),
        taskAttention: runningTask,
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(view.state).toBe("working");
      expect(view.tone).toBe("running");
      expect(view.workingText).toBe("Background work running");
      expect(view.taskAttention).toBeNull();
    });

    it.each([
      { busy: true, task: null, streamBusy: true, state: "working" as const },
      { busy: false, task: runningTask, streamBusy: false, state: "working" as const },
      {
        busy: true,
        task: { status: "idle" as const, explanation: null },
        streamBusy: true,
        state: "working" as const,
      },
    ])("exposes streamBusy and working state %#", ({ busy, task, streamBusy, state }) => {
      const view = buildHeadView({
        session: session(busy),
        taskAttention: task,
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(view.streamBusy).toBe(streamBusy);
      expect(view.state).toBe(state);
    });

    it("derives task-level attention without BrowserTaskDetail", () => {
      const view = buildHeadView({
        session: session(false),
        taskAttention: { status: "waiting", explanation: "Needs input" },
        hasActivity: false,
        activityAgeMs: 0,
        connected: true,
      });
      expect(view.state).toBe("attention");
      expect(view.showHeadLine).toBe(false);
      expect(view.attentionText).toBe("Needs input");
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
  });

  describe("headTone", () => {
    it("uses error tone for task attention errors", () => {
      expect(headTone("attention", { status: "error" })).toBe("error");
    });
  });

  describe("isTaskLevelAttention", () => {
    it("is false when an ACP decision owns the head", () => {
      expect(isTaskLevelAttention("attention", { status: "waiting" }, permission)).toBe(false);
    });
  });
});