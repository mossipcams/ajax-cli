import { describe, it, expect } from "vitest";
import { groupConversationTurns, type TurnRow } from "./groupTurns";
import type { ConversationItem } from "../session/public";

const userProse = (id: string, text = id): ConversationItem => ({ kind: "prose", id, role: "user", text });
const agentProse = (id: string, text = id): ConversationItem => ({ kind: "prose", id, role: "agent", text });
const readTool = (id: string, callId: string): ConversationItem => ({
  kind: "tool", id,
  call: { callId, title: "Read", kind: "read", status: "completed", locations: [], content: [] },
});
const workIds = (turn: { rows: TurnRow[] }) =>
  turn.rows.flatMap((row) => (row.kind === "work" ? row.items.map((item) => item.id) : []));
const looseIds = (turn: { rows: TurnRow[] }) =>
  turn.rows.flatMap((row) => (row.kind === "item" ? [row.item.id] : []));

describe("groupConversationTurns", () => {
  it("groups turns, preserves order, and routes prompts", () => {
    const items: ConversationItem[] = [
      userProse("u1", "Fix login"),
      { kind: "thought", id: "t1", text: "Checking auth" },
      readTool("x1", "c1"),
      agentProse("a1", "Updated the handler."),
      userProse("u2", "Run tests"),
      agentProse("a2", "All green."),
    ];
    const turns = groupConversationTurns(items);
    expect(turns).toHaveLength(2);
    expect(turns[0].user?.id).toBe("u1");
    expect(workIds(turns[0])).toEqual(["t1", "x1"]);
    expect(looseIds(turns[0])).toEqual(["a1"]);
    expect(turns[1].user?.id).toBe("u2");
    expect(looseIds(turns[1])).toEqual(["a2"]);

    const ordered: ConversationItem[] = [
      userProse("u1", "Fix login"), agentProse("a1", "Look"), { kind: "thought", id: "t1", text: "Checking auth" },
      readTool("x1", "c1"), agentProse("a2", "Updated"), {
        kind: "tool", id: "x2",
        call: { callId: "c2", title: "Test", kind: "execute", status: "completed", locations: [], content: [] },
      },
      agentProse("a3", "Tests pass."),
    ];
    const [turn] = groupConversationTurns(ordered);
    expect(turn.rows.map((row) => row.id)).toEqual(["a1", "work:t1", "a2", "work:x2", "a3"]);
    expect(turn.rows[1]).toMatchObject({ kind: "work" });
    expect(workIds(turn)).toEqual(["t1", "x1", "x2"]);

    const preamble = groupConversationTurns([
      { kind: "note", id: "n1", tone: "info", text: "Reconnecting" },
      agentProse("a1", "Hello"),
    ]);
    expect(preamble).toHaveLength(1);
    expect(preamble[0].user).toBeNull();
    expect(looseIds(preamble[0])).toEqual(["n1", "a1"]);

    const [permTurn] = groupConversationTurns([
      userProse("u1", "Clean up"),
      { kind: "permission", id: "q1", requestId: "r1", title: "Delete?", resolved: false },
      { kind: "permission", id: "q2", requestId: "r2", title: "Run tests?", resolved: true },
    ]);
    expect(looseIds(permTurn)).toEqual(["q1"]);
    expect(workIds(permTurn)).toEqual(["q2"]);

    const [elicTurn] = groupConversationTurns([
      userProse("u1", "Deploy"),
      { kind: "elicitation", id: "e1", requestId: "r1", message: "Pick env", resolved: false },
      { kind: "elicitation", id: "e2", requestId: "r2", message: "Confirmed", resolved: true },
    ]);
    expect(looseIds(elicTurn)).toEqual(["e1"]);
    expect(workIds(elicTurn)).toEqual(["e2"]);
  });
});