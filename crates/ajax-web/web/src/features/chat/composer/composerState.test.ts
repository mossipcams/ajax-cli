import { describe, it, expect } from "vitest";
import {
  assertComposerState,
  beginStopAndSend,
  clearQueue,
  composerIsStopping,
  composerQueuedContentBlocks,
  composerQueuedText,
  queueFollowUp,
  restoreQueuedDraft,
} from "./composerState";

const blocks = [{ type: "image" as const, data: "aGVsbG8=", mimeType: "image/png" }];
const idle = { status: "idle" as const };

describe("composerState", () => {
  it("validates stopping, queues follow-ups, and restores editable drafts", () => {
    expect(() => assertComposerState({ status: "stopping", text: "   " })).toThrow(
      "ComposerState stopping requires queued text or attachments",
    );
    const queued = queueFollowUp(idle, "Next");
    expect(composerQueuedText(queued)).toBe("Next");
    expect(composerIsStopping(queued)).toBe(false);
    const stopping = beginStopAndSend(queued);
    expect(composerIsStopping(stopping)).toBe(true);
    expect(composerQueuedText(stopping)).toBe("Next");
    expect(beginStopAndSend(idle)).toEqual(idle);
    const restored = restoreQueuedDraft(queueFollowUp(idle, "Next", blocks));
    expect(restored).toEqual({ state: idle, draft: "Next", contentBlocks: blocks });
    expect(composerQueuedContentBlocks(restored!.state)).toBeUndefined();
    expect(restoreQueuedDraft(clearQueue(idle))).toBeNull();
  });
});