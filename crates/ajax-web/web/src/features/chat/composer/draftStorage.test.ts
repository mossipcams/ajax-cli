import { afterEach, describe, expect, it } from "vitest";
import {
  clearComposerDraft,
  clearComposerPresentationState,
  clearComposerQueue,
  readComposerDraft,
  readComposerQueue,
  writeComposerDraft,
  writeComposerQueue,
} from "./draftStorage";

const HANDLE = "web/fix-login";
const IMG = [{ type: "image" as const, data: "abc", mimeType: "image/jpeg" }];
const idle = { status: "idle" as const };

afterEach(() => localStorage.clear());

describe("draftStorage", () => {
  it("round-trips, isolates, and clears composer drafts", () => {
    writeComposerDraft(HANDLE, "still typing");
    expect(readComposerDraft(HANDLE)).toBe("still typing");
    expect(localStorage.getItem("ajax.web.session.composer.draft.web%2Ffix-login")).toBe("still typing");
    expect(sessionStorage.length).toBe(0);
    writeComposerDraft(HANDLE, "draft");
    writeComposerDraft(HANDLE, "");
    expect(readComposerDraft(HANDLE)).toBe("");
    expect(localStorage.length).toBe(0);
    writeComposerDraft("web/task-a", "alpha");
    writeComposerDraft("web/task-b", "beta");
    expect(readComposerDraft("web/task-a")).toBe("alpha");
    expect(readComposerDraft("web/task-b")).toBe("beta");
    writeComposerDraft(HANDLE, "draft");
    clearComposerDraft(HANDLE);
    expect(readComposerDraft(HANDLE)).toBe("");
  });

  it("round-trips queued follow-ups and legacy rows", () => {
    writeComposerQueue(HANDLE, idle);
    writeComposerQueue(HANDLE, { status: "queued", text: "follow up after turn" });
    expect(readComposerQueue(HANDLE)).toEqual({ status: "queued", text: "follow up after turn" });
    writeComposerQueue(HANDLE, { status: "queued", text: "follow up after turn", clientMessageId: "cmid-7" });
    expect(readComposerQueue(HANDLE)).toEqual({
      status: "queued",
      text: "follow up after turn",
      clientMessageId: "cmid-7",
    });
    localStorage.setItem(
      "ajax.web.session.composer.queue.web%2Ffix-login",
      JSON.stringify({ text: "older draft" }),
    );
    expect(readComposerQueue(HANDLE)).toEqual({ status: "queued", text: "older draft" });
    writeComposerQueue(HANDLE, { status: "stopping", text: "stop and send this" });
    expect(readComposerQueue(HANDLE)).toEqual({ status: "queued", text: "stop and send this" });
  });

  it("does not persist attachment-bearing queue rows and clears empty queue state", () => {
    for (const state of [
      { status: "queued" as const, text: "with image", contentBlocks: IMG },
      { status: "queued" as const, text: "", contentBlocks: IMG },
      { status: "stopping" as const, text: "", contentBlocks: IMG },
    ]) {
      writeComposerQueue("web/x", state);
      expect(localStorage.getItem("ajax.web.session.composer.queue.web%2Fx")).toBeNull();
      expect(readComposerQueue("web/x")).toEqual(idle);
    }
    writeComposerQueue("web/x", { status: "queued", text: "queued" });
    writeComposerQueue("web/x", { status: "queued", text: "", contentBlocks: [] });
    expect(readComposerQueue("web/x")).toEqual(idle);
    expect(localStorage.length).toBe(0);
  });

  it("clearComposerPresentationState and clearComposerQueue remove stored presentation", () => {
    writeComposerDraft(HANDLE, "draft");
    writeComposerQueue(HANDLE, { status: "queued", text: "queued" });
    clearComposerPresentationState(HANDLE);
    expect(readComposerDraft(HANDLE)).toBe("");
    expect(readComposerQueue(HANDLE)).toEqual(idle);
    expect(localStorage.length).toBe(0);
    writeComposerQueue(HANDLE, { status: "queued", text: "queued" });
    clearComposerQueue(HANDLE);
    expect(readComposerQueue(HANDLE)).toEqual(idle);
  });
});