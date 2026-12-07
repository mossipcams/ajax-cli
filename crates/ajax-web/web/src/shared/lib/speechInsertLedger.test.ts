import { describe, expect, it } from "vitest";
import {
  clearSpeechInserts,
  undoPayload,
  type SpeechInsert,
} from "./speechInsertLedger";

describe("speechInsertLedger", () => {
  it("builds undo payload from plain text lengths and ignores bracketed metadata", () => {
    const records: SpeechInsert[] = [
      { text: "Hello.", bracketed: true },
      { text: " World.", bracketed: false },
    ];

    expect(undoPayload(records)).toBe("\x7f".repeat("Hello. World.".length));
    expect(undoPayload([])).toBe("");
  });

  it("clears the in-memory ledger", () => {
    const records: SpeechInsert[] = [{ text: "Hi", bracketed: false }];
    clearSpeechInserts(records);
    expect(records).toEqual([]);
  });
});
