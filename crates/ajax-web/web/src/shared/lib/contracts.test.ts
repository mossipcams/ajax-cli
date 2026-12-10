import { describe, it, expect } from "vitest";
import {
  IncompatibleResponseError,
  assertCockpit,
  assertOperationResponse,
  isTaskStatus,
} from "./contracts";

const validCockpit = {
  backend: { authority: "host-native", control_enabled: true },
  repos: { repos: [] },
  cards: [] as unknown[],
  inbox: { items: [] },
};

describe("isTaskStatus", () => {
  it.each(["running", "waiting", "idle", "error", "unknown"])("accepts %s", (status) => {
    expect(isTaskStatus(status)).toBe(true);
  });

  it.each(["done", undefined])("rejects %s", (status) => {
    expect(isTaskStatus(status)).toBe(false);
  });
});

describe("assertCockpit", () => {
  it("accepts a well-formed cockpit and unknown card status", () => {
    expect(assertCockpit(validCockpit).cards).toEqual([]);
    const withUnknown = {
      ...validCockpit,
      cards: [
        {
          qualified_handle: "x/y",
          repo: "x",
          title: "y",
          status: "unknown",
          last_activity_unix_secs: 0,
          actions: [],
        },
      ],
    };
    expect(assertCockpit(withUnknown).cards[0].status).toBe("unknown");
  });

  it.each([
    ["non-object top level", null],
    ["non-object array", []],
    ["missing cards array", { ...validCockpit, cards: undefined }],
  ] as const)("rejects %s", (_label, payload) => {
    expect(() => assertCockpit(payload)).toThrow(IncompatibleResponseError);
  });

  it.each([
    [
      "invalid card status",
      {
        ...validCockpit,
        cards: [{ qualified_handle: "x/y", repo: "x", status: "nope", actions: [] }],
      },
    ],
    [
      "malformed action",
      {
        ...validCockpit,
        cards: [
          {
            qualified_handle: "x/y",
            repo: "x",
            status: "idle",
            actions: [{ label: "no action id" }],
          },
        ],
      },
    ],
  ] as const)("rejects %s", (_label, payload) => {
    expect(() => assertCockpit(payload)).toThrow(IncompatibleResponseError);
  });
});

describe("assertOperationResponse", () => {
  it("accepts a production operation envelope", () => {
    const response = assertOperationResponse({
      ok: true,
      state_changed: true,
      output: "done",
      cockpit: validCockpit,
    });
    expect(response.ok).toBe(true);
  });

  it("rejects malformed nested cockpit and envelope fields", () => {
    expect(() =>
      assertOperationResponse({
        ok: true,
        state_changed: true,
        cockpit: { cards: "not-an-array" },
      }),
    ).toThrow(IncompatibleResponseError);
    expect(() => assertOperationResponse({ ok: "yes" })).toThrow(IncompatibleResponseError);
    expect(() => assertOperationResponse({ ok: false, error: 42 })).toThrow(
      IncompatibleResponseError,
    );
  });
});