import { describe, expect, it } from "vitest";
import { initialChatSessionReducerState } from "../session/model";
import {
  applyOptimisticPrompt,
  applyTurnEnd,
  applyTurnEvent,
} from "../session/turnProjection";

describe("cancelled turn end (#1836)", () => {
  it("appends one Stopped note after partial agent prose when the turn is cancelled", () => {
    let state = applyOptimisticPrompt(initialChatSessionReducerState, "go");
    state = applyTurnEvent(state, {
      type: "agent_message",
      text: "Partial answer before stop",
      itemId: "a1",
    });
    state = applyTurnEnd(state, "cancelled");
    const stopped = state.view.conversation.filter(
      (item) => item.kind === "note" && item.tone === "info" && item.text === "Stopped",
    );
    expect(stopped).toHaveLength(1);
    expect(state.view.conversation.at(-1)).toMatchObject({ kind: "note", text: "Stopped" });
  });

  it("does not append Stopped when the turn ends normally", () => {
    let state = applyOptimisticPrompt(initialChatSessionReducerState, "go");
    state = applyTurnEvent(state, {
      type: "agent_message",
      text: "Complete answer",
      itemId: "a1",
    });
    state = applyTurnEnd(state, "end_turn");
    expect(
      state.view.conversation.some((item) => item.kind === "note" && item.text === "Stopped"),
    ).toBe(false);
  });

  it("does not duplicate Stopped when the turn tail already has the marker", () => {
    let state = applyOptimisticPrompt(initialChatSessionReducerState, "go");
    state = applyTurnEvent(state, { type: "system_message", text: "Stopped" });
    state = applyTurnEnd(state, "cancelled");
    const stopped = state.view.conversation.filter(
      (item) => item.kind === "note" && item.text === "Stopped",
    );
    expect(stopped).toHaveLength(1);
  });
});