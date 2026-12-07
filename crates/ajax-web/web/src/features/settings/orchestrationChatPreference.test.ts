import { describe, it, expect, afterEach, vi } from "vitest";
import {
  ORCHESTRATION_CHAT_STORAGE_KEY,
  readOrchestrationChatEnabled,
  writeOrchestrationChatEnabled,
  subscribeOrchestrationChat,
} from "./orchestrationChatPreference";

afterEach(() => {
  localStorage.clear();
  vi.restoreAllMocks();
});

describe("orchestrationChatPreference", () => {
  it.each([
    ["missing key", null, true],
    ["explicit false", "false", false],
  ])("reads orchestration chat when %s", (_label, stored, expected) => {
    if (stored !== null) {
      localStorage.setItem(ORCHESTRATION_CHAT_STORAGE_KEY, stored);
    }
    expect(readOrchestrationChatEnabled()).toBe(expected);
  });

  it("persists enabled preference in localStorage", () => {
    writeOrchestrationChatEnabled(true);
    expect(localStorage.getItem(ORCHESTRATION_CHAT_STORAGE_KEY)).toBe("true");
    expect(readOrchestrationChatEnabled()).toBe(true);
    writeOrchestrationChatEnabled(false);
    expect(readOrchestrationChatEnabled()).toBe(false);
  });

  it("notifies subscribers when preference changes", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeOrchestrationChat(listener);
    writeOrchestrationChatEnabled(true);
    expect(listener).toHaveBeenCalledOnce();
    unsubscribe();
    writeOrchestrationChatEnabled(false);
    expect(listener).toHaveBeenCalledOnce();
  });
});