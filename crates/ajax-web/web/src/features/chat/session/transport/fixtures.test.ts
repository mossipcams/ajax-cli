import { describe, it, expect } from "vitest";
import { FIXTURE_COMMANDS, FIXTURE_EVENTS, FIXTURE_SNAPSHOT, snapshotJson } from "./fixtures";
import { parseServerFrame, SESSION_PROTOCOL_VERSION } from "./public";

const snapshotBase = {
  type: "snapshot" as const,
  protocolVersion: SESSION_PROTOCOL_VERSION,
  cursor: 0,
  model: "auto",
  turnState: "idle" as const,
  reset: false,
};

describe("webSessionFixtures", () => {
  it("mirrors command fixtures and parses v2 frames", () => {
    expect(Object.keys(FIXTURE_COMMANDS)).toEqual(["prompt", "cancel", "cancelKeepQueue", "setModel", "permission"]);
    expect(parseServerFrame(snapshotJson({ model: "composer-2.5", turnState: "busy" }))).toEqual({
      kind: "snapshot",
      snapshot: { ...snapshotBase, model: "composer-2.5", turnState: "busy" },
    });
    expect(parseServerFrame(JSON.stringify({ type: "event", protocolVersion: 2, cursor: 1, payload: FIXTURE_EVENTS.agentMessage }))).toEqual({
      kind: "event",
      cursor: 1,
      event: FIXTURE_EVENTS.agentMessage,
    });
    expect(FIXTURE_SNAPSHOT.busy.pendingPermission?.requestId).toBe("p1");
  });

  it("parses optional host snapshot transcriptError and promptsBlocked", () => {
    const withError = { ...snapshotBase, transcriptError: "forced append failure" };
    expect(parseServerFrame(JSON.stringify(withError))).toMatchObject({
      kind: "snapshot",
      snapshot: { transcriptError: "forced append failure" },
    });
    expect(parseServerFrame(JSON.stringify({ ...withError, promptsBlocked: true }))).toMatchObject({
      kind: "snapshot",
      snapshot: { promptsBlocked: true },
    });
    const healthy = parseServerFrame(snapshotJson());
    const notice = parseServerFrame(JSON.stringify(withError));
    expect(healthy?.kind === "snapshot" && "transcriptError" in healthy.snapshot).toBe(false);
    expect(notice?.kind === "snapshot" && "promptsBlocked" in notice.snapshot).toBe(false);
  });

  it("parses message atMs from event payloads", () => {
    const atMs = 1_735_000_000_321;
    const payload = { ...FIXTURE_EVENTS.agentMessage, atMs };
    const parsed = parseServerFrame(
      JSON.stringify({ type: "event", protocolVersion: 2, cursor: 3, payload }),
    );
    expect(parsed).toEqual({
      kind: "event",
      cursor: 3,
      event: { ...FIXTURE_EVENTS.agentMessage, atMs },
    });
  });
});