import { describe, it, expect } from "vitest";
import type { WebSessionServerEvent } from "./transport/contracts";
import { initialChatSessionReducerState, type ChatSessionView } from "./model";
import { projectWireEvent } from "./projectWireInput";
import { reduceChatSession, type ChatSessionReducerState } from "./reducer";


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

describe("reduceChatSession browser help", () => {
  it("browser help decision survives turn_end and is cleared by permission_resolved", () => {
    const request: WebSessionServerEvent = {
      type: "permission_request",
      requestId: "ajax-browser:help:1",
      title: "Help in the browser",
      detail: "Click submit",
    };
    const ended = run([request, { type: "turn_end" }]);
    expect(ended.permission.decision).toEqual({
      requestId: "ajax-browser:help:1",
      title: "Help in the browser",
      detail: "Click submit",
    });
    expect(ended.conversation[0]).toMatchObject({ kind: "permission", resolved: false });

    const resolved = reduceWire(asReducer(ended), {
      type: "permission_resolved",
      requestId: "ajax-browser:help:1",
      approved: true,
    }).view;
    expect(resolved.permission.decision).toBeNull();
    expect(resolved.conversation[0]).toMatchObject({ kind: "permission", resolved: true });
  });
});
