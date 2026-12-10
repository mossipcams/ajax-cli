import { describe, it, expect, afterEach } from "vitest";
import {
  TASK_TERMINAL_PREFERENCE_STORAGE_KEY,
  readTaskTerminalPreferred,
  writeTaskTerminalPreferred,
  clearTaskTerminalPreferred,
} from "./taskViewPreference";

afterEach(() => {
  localStorage.clear();
});

describe("taskViewPreference", () => {
  it("defaults terminal preference to false for unknown handles", () => {
    expect(readTaskTerminalPreferred("web/fix-login")).toBe(false);
  });

  it("persists and clears terminal preference per handle", () => {
    writeTaskTerminalPreferred("web/fix-login");
    expect(localStorage.getItem(TASK_TERMINAL_PREFERENCE_STORAGE_KEY)).toBe(
      JSON.stringify(["web/fix-login"]),
    );
    expect(readTaskTerminalPreferred("web/fix-login")).toBe(true);
    expect(readTaskTerminalPreferred("web/other")).toBe(false);

    writeTaskTerminalPreferred("web/a");
    writeTaskTerminalPreferred("web/b");
    clearTaskTerminalPreferred("web/a");
    expect(readTaskTerminalPreferred("web/a")).toBe(false);
    expect(readTaskTerminalPreferred("web/b")).toBe(true);
  });
});