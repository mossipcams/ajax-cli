import { describe, it, expect } from "vitest";
import {
  applyOptimisticPrompt,
  applyTurnEvent,
  failedTurnPromptToRestore,
} from "./turnProjection";
import { initialChatSessionReducerState, type ConversationItem } from "./model";

describe("failedTurnPromptToRestore", () => {
  it.each([
    {
      label: "returns the user prompt when the tail is an error note with no agent answer",
      conversation: [
        { kind: "prose", id: "u1", role: "user", text: "fix the test" },
        {
          kind: "note",
          id: "e2",
          tone: "error",
          text: "The agent stopped without a response. Check the selected model or try again.",
        },
      ] as ConversationItem[],
      expected: { promptText: "fix the test", failureKey: "e2" },
    },
    {
      label: "returns null when agent prose arrived before the error",
      conversation: [
        { kind: "prose", id: "u1", role: "user", text: "go" },
        { kind: "prose", id: "a1", role: "agent", text: "Partial answer" },
      ] as ConversationItem[],
      expected: null,
    },
    {
      label: "returns null when the only error note is the saved-message start failure",
      conversation: [
        { kind: "prose", id: "u1", role: "user", text: "fix the test" },
        {
          kind: "note",
          id: "e2",
          tone: "error",
          text: "The agent couldn't start: agent failed. Your message is saved and will be sent when it starts.",
        },
      ] as ConversationItem[],
      expected: null,
    },
    {
      label: "still returns the prompt when a different error note follows the saved-message note",
      conversation: [
        { kind: "prose", id: "u1", role: "user", text: "fix the test" },
        {
          kind: "note",
          id: "e2",
          tone: "error",
          text: "The agent couldn't start: agent failed. Your message is saved and will be sent when it starts.",
        },
        {
          kind: "note",
          id: "e3",
          tone: "error",
          text: "The agent stopped without a response. Check the selected model or try again.",
        },
      ] as ConversationItem[],
      expected: { promptText: "fix the test", failureKey: "e3" },
    },
    {
      label: "returns null when the turn did not fail",
      conversation: [
        { kind: "prose", id: "u1", role: "user", text: "hello" },
        { kind: "note", id: "n1", tone: "info", text: "Stopped" },
      ] as ConversationItem[],
      expected: null,
    },
  ])("$label", ({ conversation, expected }) => {
    expect(failedTurnPromptToRestore(conversation)).toEqual(expected);
  });
});

describe("optimistic prompt acknowledgement", () => {
  it("renders an optimistic prompt as pending until its prompt_accepted arrives", () => {
    const optimistic = applyOptimisticPrompt(initialChatSessionReducerState, "Ship it", "c1");
    expect(optimistic.view.conversation[0]).toMatchObject({
      kind: "prose",
      role: "user",
      text: "Ship it",
      clientMessageId: "c1",
      pending: true,
    });
    const accepted = applyTurnEvent(optimistic, {
      type: "prompt_accepted",
      clientMessageId: "c1",
    });
    expect(accepted.view.conversation[0]).toMatchObject({ text: "Ship it" });
    expect(accepted.view.conversation[0]).not.toHaveProperty("pending", true);
  });

  it("keeps a prompt pending when prompt_accepted names another id", () => {
    const optimistic = applyOptimisticPrompt(initialChatSessionReducerState, "Ship it", "c1");
    const next = applyTurnEvent(optimistic, {
      type: "prompt_accepted",
      clientMessageId: "other",
    });
    expect(next.view.conversation[0]).toMatchObject({ pending: true, clientMessageId: "c1" });
  });

  it("folds the server echo into the optimistic prompt by clientMessageId", () => {
    const optimistic = applyOptimisticPrompt(initialChatSessionReducerState, "Ship it", "c1");
    const echoed = applyTurnEvent(
      applyTurnEvent(optimistic, { type: "host_note", text: "note" }),
      { type: "user_message", text: "Ship it\n\n[attached: shot.png]", itemId: "u:c1" },
    );
    const users = echoed.view.conversation.filter(
      (item) => item.kind === "prose" && item.role === "user",
    );
    expect(users).toEqual([
      expect.objectContaining({
        id: "u:c1",
        text: "Ship it\n\n[attached: shot.png]",
        clientMessageId: "c1",
        pending: true,
      }),
    ]);
  });

  it("carries server atMs onto prose items", () => {
    const atMs = 1_735_000_000_000;
    const next = applyTurnEvent(initialChatSessionReducerState, {
      type: "agent_message",
      text: "Timed reply",
      itemId: "i1",
      atMs,
    });
    expect(next.view.conversation[0]).toMatchObject({
      kind: "prose",
      role: "agent",
      id: "i1",
      atMs,
    });
  });

  it("never marks a transcript-restored prompt as pending", () => {
    const restored = applyTurnEvent(initialChatSessionReducerState, {
      type: "user_message",
      text: "From the transcript",
      itemId: "t1",
    });
    expect(restored.view.conversation[0]).not.toHaveProperty("pending");
  });
});