import { describe, it, expect } from "vitest";
import { applySubmitResult, flushQueuedFollowUp, submitComposerDraft } from "./submit";
import { beginStopAndSend, clearQueue, queueFollowUp } from "./composerState";

const IMG = [{ type: "image" as const, data: "aGVsbG8=", mimeType: "image/png" }];
const RESOURCE = [{ type: "resource" as const, uri: "file:///notes.txt", text: "hello" }];
const idle = { status: "idle" as const };
const on = { connected: true };

describe("flushQueuedFollowUp", () => {
  it("flushes or ignores queued state depending on busy, connection, and stopping", () => {
    const queued = queueFollowUp(idle, "Next");
    expect(flushQueuedFollowUp({ composerState: queued, busy: true, connected: true })).toEqual({
      state: queued,
      intents: [],
    });
    expect(flushQueuedFollowUp({ composerState: queued, busy: false, connected: false })).toEqual({
      state: queued,
      intents: [],
    });
    const stopping = beginStopAndSend(queueFollowUp(idle, "Next", IMG));
    expect(flushQueuedFollowUp({ composerState: stopping, busy: false, connected: true })).toEqual({
      state: clearQueue(stopping),
      intents: [{ type: "mark_stopped" }],
    });
    const staged = queueFollowUp(idle, "Next", RESOURCE);
    expect(flushQueuedFollowUp({ composerState: staged, busy: false, connected: true })).toEqual({
      state: clearQueue(staged),
      intents: [],
    });
  });
});

describe("submitComposerDraft", () => {
  it("sends, queues, rejects, stop-and-sends, and updates queued follow-ups", () => {
    expect(
      submitComposerDraft({ ...on, busy: false, draft: "", composerState: idle, contentBlocks: IMG }),
    ).toEqual({ action: "send", text: "", clearDraft: true });
    expect(
      submitComposerDraft({ ...on, busy: true, draft: "", composerState: idle, contentBlocks: IMG }),
    ).toEqual({ action: "queue", text: "", clearDraft: true });
    expect(
      submitComposerDraft({ ...on, busy: false, draft: "   ", composerState: idle, contentBlocks: [] }),
    ).toEqual({ action: "none" });
    expect(submitComposerDraft({ ...on, busy: true, draft: "Next", composerState: idle })).toEqual({
      action: "queue",
      text: "Next",
      clearDraft: true,
    });
    const queued = queueFollowUp(idle, "Next");
    expect(submitComposerDraft({ ...on, busy: true, draft: "", composerState: queued })).toEqual({
      action: "stop_and_send",
      sendCancel: true,
      clearDraft: true,
    });
    expect(
      submitComposerDraft({ ...on, busy: true, draft: "B", composerState: queueFollowUp(idle, "A") }),
    ).toEqual({ action: "update_queue", text: "B", clearDraft: true });
    expect(
      submitComposerDraft({
        ...on,
        busy: true,
        draft: "",
        composerState: queueFollowUp(idle, "A"),
        contentBlocks: IMG,
      }),
    ).toEqual({ action: "update_queue", text: "", clearDraft: true });
  });
});

describe("applySubmitResult", () => {
  function args(overrides: Partial<Parameters<typeof applySubmitResult>[2]> = {}) {
    return { ...on, busy: true, draft: "", composerState: idle, ...overrides };
  }

  it("applies queue, update, stop, and attachment mutations (#1081)", () => {
    const aQueued = queueFollowUp(idle, "A");
    expect(
      applySubmitResult({ action: "update_queue", text: "B", clearDraft: true }, aQueued, args({ composerState: aQueued })),
    ).toEqual(queueFollowUp(idle, "B"));
    expect(
      applySubmitResult(
        { action: "stop_and_send", sendCancel: true, clearDraft: true },
        aQueued,
        args({ composerState: aQueued }),
      ),
    ).toEqual(beginStopAndSend(aQueued));
    expect(
      applySubmitResult({ action: "queue", text: "Next", clearDraft: true }, idle, args({ contentBlocks: IMG })),
    ).toEqual(queueFollowUp(idle, "Next", IMG));
    const aBlocks = queueFollowUp(idle, "A", IMG);
    expect(
      applySubmitResult(
        { action: "update_queue", text: "B", clearDraft: true },
        aBlocks,
        args({ composerState: aBlocks }),
      ),
    ).toEqual(queueFollowUp(idle, "B", IMG));
    const newBlocks = [{ type: "image" as const, data: "d29ybGQ=", mimeType: "image/jpeg" }];
    expect(
      applySubmitResult(
        { action: "update_queue", text: "", clearDraft: true },
        aQueued,
        args({ composerState: aQueued, contentBlocks: newBlocks }),
      ),
    ).toEqual(queueFollowUp(idle, "", newBlocks));
  });
});