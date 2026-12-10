import { describe, it, expect, vi } from "vitest";
import { SESSION_PROTOCOL_VERSION, type WebSessionServerEvent } from "./transport/contracts";
import { parseServerFrame } from "./transport/parse";
import { initialChatSessionReducerState, type ChatSessionEvent, type ChatSessionView } from "./model";
import { projectWireEvent } from "./projectWireInput";
import { reduceChatSession, type ChatSessionReducerState } from "./reducer";
import {
  activePlanStep,
  thoughtSnippet,
  toolCount,
} from "./selectors";
import { explainAcpError, explainOpenFailure } from "./errors";


function reduceWire(
  state: ChatSessionReducerState,
  event: WebSessionServerEvent,
): ChatSessionReducerState {
  const projected = projectWireEvent(event);
  if (!projected) return state;
  return reduceChatSession(state, { type: "event", event: projected });
}

function asReducer(view: ChatSessionView, seq = 0): ChatSessionReducerState {
  return { view, seq };
}

function run(events: (WebSessionServerEvent | { prompt: string })[]): ChatSessionView {
  const final = events.reduce<ChatSessionReducerState>(
    (state, event) =>
      "prompt" in event
        ? reduceChatSession(state, { type: "prompt", text: event.prompt })
        : reduceWire(state, event),
    initialChatSessionReducerState,
  );
  return final.view;
}

const agentMsg = (
  text: string,
  itemId = "i-agent",
  messageId?: string,
): WebSessionServerEvent => ({
  type: "message",
  role: "agent",
  text,
  itemId,
  ...(messageId ? { messageId } : {}),
});
const sessionEvent = (event: ChatSessionEvent) => ({ type: "event" as const, event });
const eventsView = (events: ChatSessionEvent[]): ChatSessionView =>
  reduceChatSession(initialChatSessionReducerState, { type: "events", events }).view;
function applySnapshotTranscript(wireEvents: WebSessionServerEvent[]): ChatSessionView {
  const events = wireEvents.map(projectWireEvent).filter((event): event is ChatSessionEvent => event !== null);
  return reduceChatSession(initialChatSessionReducerState, { type: "events", events }).view;
}

const optimistic = () =>
  reduceChatSession(initialChatSessionReducerState, {
    type: "prompt",
    text: "Ship it",
    clientMessageId: "c1",
  });

const stackedOptimistic = (event: ChatSessionEvent) =>
  reduceChatSession(
    reduceChatSession(reduceChatSession(optimistic(), { type: "prompt", text: "Earlier", clientMessageId: "c0" }), {
      type: "prompt",
      text: "Ship it too",
      clientMessageId: "c2",
    }),
    { type: "event", event },
  );

const toolCall = (
  callId: string,
  overrides: Partial<Extract<WebSessionServerEvent, { type: "tool_call" }>> = {},
): WebSessionServerEvent => ({
  type: "tool_call",
  callId,
  title: "Read config",
  kind: "read",
  status: "pending",
  locations: ["/repo/src/config.ts"],
  ...overrides,
});

describe("reduceChatSession", () => {
  it("ready settles the turn state (#1031)", () => {
    const busy = reduceWire(initialChatSessionReducerState, agentMsg("working"));
    expect(reduceWire(busy, { type: "ready", model: "gpt-5.6-sol", busy: false, reset: false }).view.turn.busy).toBe(false);
    expect(reduceWire(busy, { type: "ready" }).view.turn.busy).toBe(true);
    const batch = reduceChatSession(initialChatSessionReducerState, {
      type: "events",
      events: [
        { type: "session_ready", busy: false, reset: true },
        { type: "user_message", text: "Question", itemId: "u1" },
        { type: "agent_message", text: "Answer", itemId: "a1" },
        { type: "turn_end", stopReason: "end_turn" },
        { type: "session_ready", busy: false, reset: false },
      ],
    });
    expect(batch.view.conversation).toMatchObject([
      { kind: "prose", role: "user", text: "Question" },
      { kind: "prose", role: "agent", text: "Answer" },
    ]);
    expect(batch.view.turn.busy).toBe(false);
    const prior = run([agentMsg("one", "i1"), agentMsg("two", "i2")]);
    expect(
      reduceWire(reduceWire(asReducer(prior), { type: "ready", busy: false, reset: false }), agentMsg("three", "i3"))
        .view.conversation.map((item) => (item.kind === "prose" ? item.text : null)),
    ).toEqual(["one", "two", "three"]);
    const reset = reduceWire(asReducer(run([agentMsg("one", "i1")])), { type: "ready", busy: false, reset: true });
    const afterReset = reduceWire(reset, agentMsg("two", "i2")).view;
    expect(afterReset.conversation).toHaveLength(1);
    expect(afterReset.conversation[0]).toMatchObject({
      kind: "prose",
      role: "agent",
      text: "two",
      id: "i2",
    });
  });
  it("does not put host notes to work", () => {
    const state = reduceWire(initialChatSessionReducerState, {
      type: "message",
      role: "note",
      text: "Model context reset after restart. Prior turns are still visible here.",
    });
    expect(state.view.turn.busy).toBe(false);
    expect(state.view.conversation.at(-1)).toEqual(expect.objectContaining({ kind: "note", tone: "info" }));
  });

  it.each([
    [
      "legacy agent without itemId",
      [{ type: "message", role: "agent", text: "Hello from v1" }],
      1,
      { kind: "prose", role: "agent", text: "Hello from v1" },
    ],
    [
      "replace by itemId",
      [agentMsg("Hello ", "i1"), agentMsg("Hello world", "i1")],
      1,
      { kind: "prose", role: "agent", text: "Hello world", id: "i1" },
    ],
    [
      "cumulative snapshot",
      [agentMsg("Hel", "i1"), agentMsg("Hello", "i1")],
      1,
      { kind: "prose", role: "agent", text: "Hello", id: "i1" },
    ],
    [
      "duplicate user echo",
      [
        { type: "message", role: "user", text: "Fix it", itemId: "u1" },
        { type: "message", role: "user", text: "Fix it", itemId: "u1" },
      ],
      1,
      { kind: "prose", role: "user", text: "Fix it" },
    ],
    [
      "messageId lane unchanged",
      [agentMsg("Hello again", "i-m1", "m1")],
      1,
      { text: "Hello again", id: "i-m1" },
    ],
  ] as const)("%s", (_label, events, count, match) => {
    const state = run([...events]);
    expect(state.conversation).toHaveLength(count);
    expect(state.conversation[0]).toMatchObject(match);
  });

  it("starts a new paragraph when a tool run interrupts agent prose", () => {
    const state = run([agentMsg("Reading", "i-read"), toolCall("c1"), agentMsg("Done", "i-done")]);
    expect(state.conversation.map((item) => item.kind)).toEqual(["prose", "tool", "prose"]);
    expect(state.conversation[0]).toMatchObject({ text: "Reading" });
    expect(state.conversation[2]).toMatchObject({ text: "Done" });
  });

  it("splits one role's stream when the harness changes messageId", () => {
    const state = run([agentMsg("First answer", "i-m1", "m1"), agentMsg("Second answer", "i-m2", "m2")]);
    expect(state.conversation).toHaveLength(2);
    expect(state.conversation[0]).toMatchObject({ text: "First answer" });
    expect(state.conversation[1]).toMatchObject({ text: "Second answer" });
  });

  it("tool call projection merges updates and preserves content", () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(1_000);
      let timed = reduceWire(initialChatSessionReducerState, toolCall("c1"));
      vi.setSystemTime(3_500);
      timed = reduceWire(timed, toolCall("c1", { status: "completed" }));
      expect(timed.view.conversation.find((item) => item.kind === "tool")?.call).toMatchObject({
        startedAt: 1_000,
        endedAt: 3_500,
      });
    } finally {
      vi.useRealTimers();
    }
    expect(run([toolCall("c1", { status: "in_progress" })]).conversation.find((item) => item.kind === "tool")?.call.endedAt).toBeUndefined();
    const merged = run([toolCall("c1"), toolCall("c1", { status: "completed", title: "", kind: "", locations: [] })]);
    expect(toolCount(merged.conversation)).toBe(1);
    expect(merged.conversation[0]).toMatchObject({
      kind: "tool",
      call: { callId: "c1", status: "completed", title: "Read config", kind: "read", locations: ["/repo/src/config.ts"] },
    });
    expect(
      run([toolCall("c1", { status: "completed" }), toolCall("c2", { status: "in_progress" })])
        .conversation.find((item) => item.kind === "tool" && item.call.status === "in_progress")?.call.callId,
    ).toBe("c2");
  });

  it.each([
    [
      [toolCall("c1"), agentMsg("thinking out loud", "i-thought"), toolCall("c1", { status: "completed" })],
      ["tool", "prose"],
      { kind: "tool", call: { status: "completed" } },
    ],
    [
      [toolCall("c1", { kind: "edit", status: "completed", content: [{ type: "diff", path: "/repo/a.ts", oldText: "a", newText: "b" }] })],
      ["tool"],
      { kind: "tool", call: { content: [{ type: "diff", path: "/repo/a.ts", oldText: "a", newText: "b" }] } },
    ],
    [
      [toolCall("c1", { content: [{ type: "text", text: "output" }] }), toolCall("c1", { status: "completed" })],
      ["tool"],
      { kind: "tool", call: { status: "completed", content: [{ type: "text", text: "output" }] } },
    ],
  ] as const)("tool call projection preserves merged rows", (events, kinds, match) => {
    const view = run([...events]);
    expect(view.conversation.map((item) => item.kind)).toEqual([...kinds]);
    expect(view.conversation[0]).toMatchObject(match);
  });

  it("keeps reasoning as its own item rather than folding it into prose", () => {
    const thinking = run([{ type: "message", role: "thought", text: "the router", itemId: "i-thought" }]);
    expect(thinking.turn.busy).toBe(true);
    expect(thinking.conversation).toHaveLength(1);
    expect(thinking.conversation[0]).toMatchObject({ kind: "thought", text: "the router" });
    expect(reduceWire(asReducer(thinking), agentMsg("Found it", "i-found")).view.conversation.map((item) => item.kind)).toEqual([
      "thought",
      "prose",
    ]);
    expect(
      run([
        { type: "message", role: "thought", text: "first", itemId: "t1" },
        { type: "message", role: "thought", text: "second pass", itemId: "t2" },
      ]).conversation.filter((item) => item.kind === "thought").at(-1)?.text,
    ).toBe("second pass");
  });

  it("status_frames_are_ignored_like_unknown_events", () => {
    const frame = (payload: object) =>
      JSON.stringify({ type: "event", protocolVersion: SESSION_PROTOCOL_VERSION, cursor: 1, payload });
    const statusFrame = frame({ type: "status", state: "running", detail: "Indexing workspace" });
    const unknownFrame = frame({ type: "not_a_real_event", state: "running", detail: "Indexing workspace" });
    expect(parseServerFrame(statusFrame)).toBeNull();
    expect(parseServerFrame(statusFrame)).toEqual(parseServerFrame(unknownFrame));
  });

  it("#1047 plan rows belong to turns", () => {
    const planRows = (events: (WebSessionServerEvent | { prompt: string })[]) =>
      run(events).conversation.filter((item) => item.kind === "plan");
    const inPlacePlan = planRows([
      { type: "plan", entries: [{ content: "Read", status: "pending" }] },
      { type: "plan", entries: [{ content: "Read", status: "completed" }, { content: "Patch", status: "in_progress" }] },
    ]).at(-1);
    expect(inPlacePlan?.entries).toEqual([
      { content: "Read", status: "completed" },
      { content: "Patch", status: "in_progress" },
    ]);
    expect(activePlanStep(inPlacePlan?.entries ?? [])).toBe("Patch");
    const twoTurn = planRows([
      { prompt: "first task" },
      { type: "plan", entries: [{ content: "Read", status: "pending" }] },
      { type: "turn_end" },
      { prompt: "second task" },
      { type: "plan", entries: [{ content: "Deploy", status: "in_progress" }] },
    ]);
    expect(twoTurn).toHaveLength(2);
    expect(twoTurn[0]).toMatchObject({ entries: [{ content: "Read", status: "pending" }] });
    expect(twoTurn[1]).toMatchObject({ entries: [{ content: "Deploy", status: "in_progress" }] });
    expect(activePlanStep(twoTurn[1].entries)).toBe("Deploy");
    expect(
      planRows([
        { prompt: "first task" },
        { type: "plan", entries: [{ content: "Read", status: "pending" }] },
        { type: "turn_end" },
        { prompt: "second task" },
        { type: "plan", entries: [{ content: "Deploy", status: "pending" }] },
        {
          type: "plan",
          entries: [
            { content: "Deploy", status: "completed" },
            { content: "Verify", status: "in_progress" },
          ],
        },
      ])[1],
    ).toMatchObject({
      entries: [
        { content: "Deploy", status: "completed" },
        { content: "Verify", status: "in_progress" },
      ],
    });
    expect(
      planRows([
        { type: "plan", entries: [{ content: "Warmup", status: "pending" }] },
        { type: "plan", entries: [{ content: "Warmup", status: "completed" }] },
      ]),
    ).toEqual([expect.objectContaining({ entries: [{ content: "Warmup", status: "completed" }] })]);
    const afterPrompt = planRows([
      { type: "plan", entries: [{ content: "Warmup", status: "pending" }] },
      { prompt: "go" },
      { type: "plan", entries: [{ content: "Turn plan", status: "in_progress" }] },
    ]);
    expect(afterPrompt).toHaveLength(2);
    expect(afterPrompt[0]).toMatchObject({ entries: [{ content: "Warmup", status: "pending" }] });
    expect(afterPrompt[1]).toMatchObject({ entries: [{ content: "Turn plan", status: "in_progress" }] });
    expect(
      planRows([
        { prompt: "go" },
        { type: "plan", entries: [{ content: "Step one", status: "in_progress" }] },
        { type: "plan", entries: [{ content: "Step one", status: "completed" }] },
      ]),
    ).toHaveLength(1);
    expect(
      activePlanStep(
        planRows([
          { prompt: "first" },
          { type: "plan", entries: [{ content: "Step one", status: "in_progress" }] },
          { type: "turn_end", stopReason: "end_turn" },
          { prompt: "second" },
          { type: "plan", entries: [{ content: "Step two", status: "in_progress" }] },
          { type: "turn_end", stopReason: "end_turn" },
        ]).at(-1)?.entries ?? [],
      ),
    ).toBe("Step two");
  });

  it("formats a one-line thought snippet for the head", () => {
    expect(thoughtSnippet("Checking\n  the router")).toBe("Checking the router");
    expect(thoughtSnippet("x".repeat(130))).toHaveLength(120);
    expect(thoughtSnippet("x".repeat(130)).endsWith("…")).toBe(true);
    const long =
      "Looking for the lifecycle hook in the router module that handles session state transitions";
    expect(thoughtSnippet(long, 60)).toMatch(/\bthat…$/);
    expect(thoughtSnippet(long, 60)).not.toMatch(/…\w/);
  });

  it("tracks context pressure as one current value, not a row per update", () => {
    const state = run([{ type: "usage", used: 10, size: 100 }, { type: "usage", used: 40, size: 100 }]);
    expect(state.conversation).toHaveLength(0);
    expect(state.usage.context).toEqual({ used: 40, size: 100 });
    expect(run([{ type: "usage", used: 0, size: 0 }]).usage.context).toBeNull();
  });

  it("strips markdown backticks from permission titles at the projection boundary (#1046)", () => {
    const bare = run([
      { type: "permission_request", requestId: "7", title: "`cargo test`", detail: "cargo test -p foo" },
    ]);
    expect(bare.permission.decision).toEqual({ requestId: "7", title: "cargo test", detail: "cargo test -p foo" });
    expect(bare.conversation).toEqual([
      expect.objectContaining({ kind: "permission", requestId: "7", title: "cargo test", resolved: false }),
    ]);
    const prompted = run([
      { prompt: "clean up" },
      {
        type: "permission_request",
        requestId: "p1",
        title: "Run `rm -rf target/debug`",
        detail: "Deletes 2.1 GB.",
      },
    ]);
    expect(prompted.permission.decision?.title).toBe("Run rm -rf target/debug");
    expect(prompted.conversation.find((item) => item.kind === "permission")).toMatchObject({
      title: "Run rm -rf target/debug",
    });
  });

  it("permission head lifecycle (#1018)", () => {
    const request: WebSessionServerEvent = { type: "permission_request", requestId: "7", title: "Run tests?", detail: "cargo test" };
    const state = run([request]);
    expect(state.permission.decision).toEqual({ requestId: "7", title: "Run tests?", detail: "cargo test" });
    const decided = reduceChatSession(asReducer(state), { type: "decided" }).view;
    expect(decided.permission.decision).toBeNull();
    expect(decided.conversation[0]).toMatchObject({ kind: "permission", resolved: true });
    const resolved = run([request, { type: "permission_resolved", requestId: "7", approved: true }]);
    expect(resolved.permission.decision).toBeNull();
    expect(resolved.conversation[0]).toMatchObject({ kind: "permission", resolved: true });
    expect(reduceWire(asReducer(decided), request).view.conversation.filter((item) => item.kind === "permission")).toHaveLength(1);
    const ended = run([request, { type: "turn_end" }]);
    expect(ended.conversation[0]).toMatchObject({ kind: "permission", resolved: true });
    expect(reduceWire(asReducer(ended), request).view.conversation.filter((item) => item.kind === "permission")).toHaveLength(1);
  });

  it("elicitation head lifecycle", () => {
    const schema = { type: "object", properties: { target: { type: "string", title: "Target" } } };
    const state = run([{ type: "elicitation_request", requestId: "e1", message: "Pick a target", schema }]);
    expect(state.elicitation.decision).toMatchObject({ requestId: "e1", message: "Pick a target" });
    expect(reduceChatSession(asReducer(state), { type: "elicitation_answered" }).view.conversation[0]).toMatchObject({
      kind: "elicitation",
      resolved: true,
    });
    expect(
      run([
        { type: "elicitation_request", requestId: "e1", message: "Pick a target", schema },
        { type: "elicitation_resolved", requestId: "e1", action: "accept" },
      ]).elicitation.decision,
    ).toBeNull();
  });

  it("turn busy state and boundaries", () => {
    const busy = run([{ prompt: "Fix the test" }]);
    expect(busy.turn.busy).toBe(true);
    expect(busy.conversation[0]).toMatchObject({ kind: "prose", role: "user", text: "Fix the test" });
    expect(reduceWire(asReducer(busy), { type: "message", role: "user", text: "Fix the test" }).view.conversation).toHaveLength(1);
    expect(reduceWire(asReducer(busy), { type: "turn_end" }).view.turn.busy).toBe(false);
    expect(run([{ prompt: "go" }, { type: "turn_end", stopReason: "error" }]).conversation[1]).toMatchObject({
      kind: "note",
      tone: "error",
      text: "The agent stopped without a response. Check the selected model or try again.",
    });
    expect(
      run([agentMsg("first turn", "i-1"), { type: "turn_end" }, agentMsg("second turn", "i-2")]).conversation.map((item) => item.kind),
    ).toEqual(["prose", "prose"]);
    expect(run([{ prompt: "go" }, { type: "error", message: "ACP process exited" }]).conversation[1]).toMatchObject({
      kind: "note",
      tone: "error",
      text: "Agent stopped. Send a message to restart it.",
    });
  });

  it("#1045 failed-turn error notes", () => {
    expect(
      run([{ prompt: "go" }, { type: "error", message: "ACP process exited" }, { type: "turn_end", stopReason: "error" }]).conversation.filter(
        (item) => item.kind === "note" && item.tone === "error",
      ),
    ).toEqual([expect.objectContaining({ text: "Agent stopped. Send a message to restart it." })]);
    const answered = run([{ prompt: "go" }, agentMsg("Partial answer before the stop", "i-answer"), { type: "turn_end", stopReason: "error" }]);
    expect(answered.conversation.map((item) => item.kind)).toEqual(["prose", "prose"]);
    expect(answered.conversation.some((item) => item.kind === "note" && item.tone === "error")).toBe(false);
  });

  it("#1044 turn end settles tool calls", () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(2_000);
      const cancelled = run([toolCall("c1", { status: "in_progress" }), { type: "turn_end", stopReason: "cancelled" }]);
      expect(cancelled.turn.busy).toBe(false);
      expect(cancelled.conversation[0]).toMatchObject({ kind: "tool", call: { status: "cancelled", endedAt: 2_000 } });
      expect(cancelled.conversation.some((item) => item.kind === "tool" && ["pending", "in_progress"].includes(item.call.status))).toBe(false);
      expect(run([toolCall("c2", { status: "pending" }), { type: "turn_end", stopReason: "error" }]).conversation[0]).toMatchObject({
        kind: "tool",
        call: { status: "failed", endedAt: 2_000 },
      });
    } finally {
      vi.useRealTimers();
    }
    expect(run([toolCall("c1", { status: "completed" }), toolCall("c2", { status: "failed" }), toolCall("c3", { status: "in_progress" }), { type: "turn_end" }]).conversation.map((item) => (item.kind === "tool" ? item.call.status : null))).toEqual(["completed", "failed", "cancelled"]);
    const fourTools = run([toolCall("c1", { kind: "read", status: "completed" }), toolCall("c2", { kind: "read", status: "completed" }), toolCall("c3", { kind: "edit", status: "completed" }), toolCall("c4", { kind: "search", status: "failed" }), { type: "turn_end" }]);
    expect(fourTools.turn.busy).toBe(false);
    expect(toolCount(fourTools.conversation)).toBe(4);
    expect(fourTools.conversation.map((item) => item.kind)).toEqual(["tool", "tool", "tool", "tool"]);
  });

  it("#1040 dedupes consecutive identical session errors but keeps a distinct connection-loss note", () => {
    const authMsg = "ACP session/new failed: Authentication required";
    const errorNotes = run([
      { type: "error", message: authMsg },
      { type: "error", message: authMsg },
      { type: "error", message: "ACP process exited" },
    ]).conversation.filter((item) => item.kind === "note" && item.tone === "error");
    expect(errorNotes).toHaveLength(2);
    expect(errorNotes[0]).toMatchObject({ text: authMsg });
    expect(errorNotes[1]).toMatchObject({ text: "Agent stopped. Send a message to restart it." });
  });

  it.each([
    [{ type: "artifact", kind: "x", title: "", body: "" }],
    [{ type: "artifact", kind: "x", title: "Modes", body: "{}" }],
  ] as const)("drops unknown artifacts instead of pretty-printing them", (event) => {
    expect(run([event]).conversation).toHaveLength(0);
  });

  const runningCall = {
    type: "tool_call" as const,
    callId: "c1",
    title: "npm run web:test",
    kind: "execute",
    status: "in_progress" as const,
    locations: [] as string[],
    content: [] as object[],
  };

  it.each([
    ["cancelled", "in_progress", "cancelled"],
    ["error", "in_progress", "failed"],
    ["cancelled", "completed", "completed"],
  ] as const)("a turn that ends leaves nothing running: turn_end %s", (stopReason, callStatus, expectedStatus) => {
    const view = run([{ prompt: "run the tests" }, { ...runningCall, status: callStatus }, { type: "turn_end", stopReason }]);
    expect(view.conversation.find((item) => item.kind === "tool")?.call.status).toBe(expectedStatus);
    expect(view.turn.busy).toBe(false);
  });

  const errorNotes = (view: ChatSessionView) => view.conversation.filter((item) => item.kind === "note" && item.tone === "error");

  it.each([
    ["host already explained", [{ prompt: "run nextest" }, { type: "error", message: "cargo nextest exited 101." }, { type: "turn_end", stopReason: "error" }], 1],
    ["agent answer present", [{ prompt: "run nextest" }, { type: "message", role: "agent", text: "Tests failed on lifecycle.rs.", itemId: "a1" }, { type: "turn_end", stopReason: "error" }], 0],
    ["nothing to show", [{ prompt: "run nextest" }, { type: "turn_end", stopReason: "error" }], 1],
  ] as const)("a failed turn is reported once: %s", (_label, events, count) => {
    expect(errorNotes(run([...events]))).toHaveLength(count);
  });

  it("passes through already-human messages", () => {
    const message = "Lost the session connection. Reopen the task to try again.";
    expect(explainAcpError(message)).toBe(message);
  });

  it.each([
    ["internal error", /rejected that request/i, []],
    ["ACP process exited", /Send a message to restart it/i, []],
    ["Agent process exited", /Send a message to restart it/i, []],
    ["acp request timed out", /did not answer in time/i, []],
    [
      "Cannot block the current thread from within a runtime. This happens because a function attempted to block the current thread while the thread is being used to drive asynchronous tasks.",
      /Could not save the selected model/i,
      [],
    ],
    ["session task stopped", /session worker stopped/i, []],
    ["RetriableError: connection reset by peer", /connection was interrupted/i, ["RetriableError"]],
    [
      "RetriableError: [canceled] http/2 stream closed with error code CANCEL (0x8)",
      /connection was interrupted/i,
      ["RetriableError", "http/2"],
    ],
    [
      "Error: RetriableError: [canceled] http/2 stream closed with error code CANCEL (0x8)",
      /connection was interrupted/i,
      ["RetriableError", "http/2"],
    ],
  ] as const)("maps ACP error copy", (raw, pattern, forbidden) => {
    const out = explainAcpError(raw);
    expect(out).toMatch(pattern);
    for (const part of forbidden) expect(out).not.toContain(part);
  });

  it.each([
    [
      { agent: "Claude", status_explanation: "Running", session_capable: false },
      { contains: ["orchestration chat", "Claude"], excludes: ["Cursor"] },
    ],
    [
      { agent: "Cursor", status_explanation: "Worktree missing", session_capable: true },
      { contains: ["Worktree missing"], excludes: [] },
    ],
    [null, { contains: ["worktree"], excludes: [] }],
  ] as const)("open failure copy", (detail, { contains, excludes }) => {
    const message = explainOpenFailure(detail);
    for (const part of contains) expect(message).toMatch(new RegExp(part, "i"));
    for (const part of excludes) expect(message).not.toContain(part);
  });

  it("projects snapshot transcriptError and promptsBlocked, then clears omitted fields", () => {
    const failed = reduceChatSession(initialChatSessionReducerState, {
      type: "event",
      event: { type: "transcript_snapshot", transcriptError: "forced append failure" },
    });
    expect(failed.view.transcriptError).toBe("forced append failure");
    expect(reduceWire(initialChatSessionReducerState, { type: "usage", used: 50_000, size: 200_000 }).view.usage.context).toEqual({
      used: 50_000,
      size: 200_000,
    });
    expect(reduceChatSession(failed, { type: "event", event: { type: "transcript_snapshot" } }).view.transcriptError).toBeUndefined();
    const blocked = reduceChatSession(initialChatSessionReducerState, {
      type: "event",
      event: { type: "transcript_snapshot", transcriptError: "forced append failure", promptsBlocked: true },
    });
    expect(blocked.view.promptsBlocked).toBe(true);
    const notice = reduceChatSession(blocked, {
      type: "event",
      event: { type: "transcript_snapshot", transcriptError: "activity report failed" },
    });
    expect(notice.view.transcriptError).toBe("activity report failed");
    expect(notice.view.promptsBlocked).toBeUndefined();
  });

  it("session_error after an optimistic prompt clears Sending…", () => {
    const failed = reduceChatSession(optimistic(), { type: "event", event: { type: "session_error", message: "prompt rejected by host" } });
    expect(failed.view.conversation[0]).toMatchObject({ text: "Ship it", pending: false });
    expect(failed.view.turn.busy).toBe(false);
  });

  it("turn_end error after an optimistic prompt clears Sending…", () => {
    expect(reduceChatSession(optimistic(), { type: "event", event: { type: "turn_end", stopReason: "error" } }).view.conversation[0]).toMatchObject({
      text: "Ship it",
      pending: false,
    });
  });

  it.each([
    [
      "session_error clears only the failed optimistic prompt",
      { type: "session_error" as const, message: "prompt rejected by host" },
      [
        { text: "Ship it", pending: true },
        { text: "Earlier", pending: true },
        { text: "Ship it too", pending: false },
      ],
    ],
    [
      "turn_end leaves an unaccepted prompt pending",
      { type: "turn_end" as const, stopReason: "end_turn" as const },
      [{ pending: true }],
    ],
  ])("optimistic prompts: %s", (_label, event, matches) => {
    const state = "message" in event ? stackedOptimistic(event) : reduceChatSession(optimistic(), { type: "event", event });
    matches.forEach((match, index) => expect(state.view.conversation[index]).toMatchObject(match));
  });

const olderHistoryPrefix: WebSessionServerEvent[] = [
  { type: "message", role: "user", text: "old question", itemId: "u-old" },
  agentMsg("old part one...", "a-old"),
  agentMsg("old answer", "a-old"),
  toolCall("c-old", { status: "in_progress" }),
  toolCall("c-old", { status: "completed" }),
  agentMsg("after the tool", "a-old2"),
  { type: "turn_end", stopReason: "end_turn" },
];
const historyTurnChunks = Array.from({ length: 4 }, (_, index) => [
  { type: "message", role: "user", text: `question ${index}`, itemId: `u-${index}` },
  agentMsg(`partial ${index}`, `a-${index}`),
  agentMsg(`answer ${index}`, `a-${index}`),
  { type: "turn_end", stopReason: "end_turn" },
] as WebSessionServerEvent[]);

  it.each([
    [5, 2, true],
    [2, 2, false],
  ])("history_bounds records from=%i floor=%i (hasMore=%s)", (from, floor, hasMore) => {
    const state = reduceChatSession(initialChatSessionReducerState, sessionEvent({ type: "history_bounds", from, floor }));
    expect(state.view.serverHistory).toEqual({ from, floor });
    expect(state.view.serverHistory!.from > state.view.serverHistory!.floor).toBe(hasMore);
  });

  it.each([
    [true, undefined],
    [false, { from: 9, floor: 0 }],
  ] as const)("ready reset %s clears serverHistory when applicable", (reset, retained) => {
    let state = reduceChatSession(initialChatSessionReducerState, sessionEvent({ type: "history_bounds", from: 9, floor: 0 }));
    state = reduceChatSession(state, sessionEvent({ type: "session_ready", busy: false, reset }));
    expect(state.view.serverHistory).toEqual(retained);
  });

  it("an empty prepend only moves serverHistory.from and keeps the floor", () => {
    const prior = eventsView([{ type: "agent_message", text: "Answer", itemId: "a1" }]);
    const start = reduceChatSession(asReducer(prior), sessionEvent({ type: "history_bounds", from: 10, floor: 3 }));
    const next = reduceChatSession(start, sessionEvent({ type: "prepend", events: [], from: 4 }));
    expect(next.view.conversation).toEqual(start.view.conversation);
    expect(next.view.serverHistory).toEqual({ from: 4, floor: 3 });
    expect(next).toEqual({ ...start, view: { ...start.view, serverHistory: { from: 4, floor: 3 } } });
  });

  it("a prepend without prior bounds initializes the window at its own cursor", () => {
    const next = reduceChatSession(initialChatSessionReducerState, sessionEvent({ type: "prepend", events: [], from: 7 }));
    expect(next.view.serverHistory).toEqual({ from: 7, floor: 7 });
    expect(next.view.conversation).toHaveLength(0);
  });

  it("prepend leaves turn, permission, elicitation, usage, and model untouched", () => {
    const prior = eventsView([
      { type: "agent_message", text: "partial", itemId: "a-live" },
      { type: "permission_request", requestId: "p9", title: "Run tests?", detail: "cargo test" },
      { type: "context_usage", used: 40, size: 100 },
    ]);
    prior.elicitation = { decision: { requestId: "e-live", message: "Choose", schema: {}, fields: [] }, resolvedIds: ["e-done"] };
    prior.model = { confirmedModel: "current-model", configOptions: [], availableCommands: [] };
    const state = reduceChatSession(asReducer(prior), sessionEvent({
      type: "prepend",
      events: [
        { type: "agent_message", text: "older answer", itemId: "a-old" },
        { type: "context_usage", used: 1, size: 10 },
        { type: "turn_end" },
      ],
      from: 1,
    }));
    expect(state.view).toMatchObject({
      turn: prior.turn,
      permission: prior.permission,
      elicitation: prior.elicitation,
      usage: prior.usage,
      model: prior.model,
    });
    const ids = state.view.conversation.map((item) => item.id);
    expect(ids[0]).toBe("a-old");
    expect(ids.slice(1)).toEqual(prior.conversation.map((item) => item.id));
    expect(state).toEqual({ ...asReducer(prior), view: { ...prior, conversation: state.view.conversation, serverHistory: state.view.serverHistory } });
    prior.conversation.forEach((item, index) => {
      expect(state.view.conversation.at(index - prior.conversation.length)).toBe(item);
    });
  });

  it("offsets a colliding generated id on the prepended page without renumbering live items", () => {
    const prior = run([{ type: "message", role: "agent", text: "live note" }]);
    expect(prior.conversation[0].id).toBe("e1");
    const state = reduceChatSession(asReducer(prior), sessionEvent({ type: "prepend", events: [{ type: "host_note", text: "older" }], from: 1 }));
    const ids = state.view.conversation.map((item) => item.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids[0]).not.toBe("e1");
    expect(state.view.conversation.at(-1)).toMatchObject({ id: "e1", text: "live note" });
  });

  it.each([0, 1, 2, 3])("tail + prepend on a user-message boundary deep-equals the whole transcript (split %i)", (split) => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(1_000);
      const prefix = [...olderHistoryPrefix, ...historyTurnChunks.slice(0, split).flat()];
      const tail = historyTurnChunks.slice(split).flat();
      const whole = run([...prefix, ...tail]);
      const events = prefix.map(projectWireEvent).filter((e): e is ChatSessionEvent => e !== null);
      expect(events).toHaveLength(prefix.length);
      const state = reduceChatSession(asReducer(run(tail)), sessionEvent({ type: "prepend", events, from: 1 }));
      expect(state.view.conversation).toEqual(whole.conversation);
      expect(state.view.conversation.find((item) => item.id === "a-old")).toMatchObject({ text: "old answer" });
      expect(state.view.conversation.filter((item) => item.kind === "tool")).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([undefined, false, true])("wire ready reset clears bounds with busy=%s", (busy) => {
    const state = reduceChatSession(initialChatSessionReducerState, sessionEvent({ type: "history_bounds", from: 9, floor: 2 }));
    expect(reduceWire(state, { type: "ready", reset: true, busy }).view.serverHistory).toBeUndefined();
    expect(reduceWire(state, { type: "ready", reset: false, busy }).view.serverHistory).toEqual({ from: 9, floor: 2 });
    expect(reduceWire(state, { type: "ready", busy }).view.serverHistory).toEqual({ from: 9, floor: 2 });
  });

  it("#1352 yields the identical conversation for compacted and uncompacted streams", () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(1_000);
      const userMsg: WebSessionServerEvent = { type: "message", role: "user", text: "Question", itemId: "u1" };
      const turnEnd: WebSessionServerEvent = { type: "turn_end", stopReason: "end_turn" };
      const completedTool = toolCall("c1", { status: "completed" });
      const whole = applySnapshotTranscript([
        userMsg,
        { type: "message", role: "agent", text: "He", itemId: "i1" },
        { type: "message", role: "thought", text: "Th", itemId: "i2" },
        { type: "message", role: "agent", text: "Hello", itemId: "i1" },
        { type: "message", role: "thought", text: "Think", itemId: "i2" },
        { type: "message", role: "agent", text: "Hello world", itemId: "i1" },
        completedTool,
        turnEnd,
      ]);
      const compactedView = applySnapshotTranscript([
        userMsg,
        { type: "message", role: "agent", text: "Hello world", itemId: "i1" },
        { type: "message", role: "thought", text: "Think", itemId: "i2" },
        completedTool,
        turnEnd,
      ]);
      expect(whole.conversation.map((item) => item.id)).toEqual(["u1", "i1", "i2", "e1"]);
      expect(whole.conversation.filter((item) => item.kind === "prose")).toHaveLength(2);
      expect(compactedView.conversation).toEqual(whole.conversation);
      expect(compactedView.conversation[1]).toMatchObject({ kind: "prose", role: "agent", text: "Hello world" });
      expect(compactedView.conversation[2]).toMatchObject({ kind: "thought", text: "Think" });
      expect(compactedView.conversation[3]).toMatchObject({ kind: "tool" });
    } finally {
      vi.useRealTimers();
    }
  });
});
