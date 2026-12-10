import { describe, it, expect } from "vitest";
import {
  STATUS_ORDER,
  statusRank,
  filterByProject,
  sortCards,
  statusMeta,
  taskRowStatus,
  relativeTime,
  formatDuration,
} from "./state";
import type { BrowserTaskCard } from "./types";

const card = (handle: string, status: BrowserTaskCard["status"]): BrowserTaskCard => ({
  id: handle,
  qualified_handle: handle,
  repo: handle.split("/")[0],
  title: handle,
  status,
  last_activity_unix_secs: 0,
  actions: [],
});

describe("state presentation helpers", () => {
  it("ranks and sorts task cards for the cockpit list", () => {
    expect(STATUS_ORDER).toEqual(["running", "waiting", "error", "idle", "unknown"]);
    expect(statusRank("running")).toBeLessThan(statusRank("waiting"));
    expect(statusRank("waiting")).toBeLessThan(statusRank("error"));
    expect(statusRank("error")).toBeLessThan(statusRank("idle"));
    expect(statusRank("idle")).toBeLessThan(statusRank("unknown"));

    expect(
      sortCards([card("web/b", "idle"), card("web/a", "running"), card("web/c", "running")]).map(
        (c) => c.qualified_handle,
      ),
    ).toEqual(["web/a", "web/c", "web/b"]);

    const stale = { ...card("web/a", "running"), last_activity_unix_secs: 100 };
    const fresh = { ...card("web/c", "running"), last_activity_unix_secs: 500 };
    const twin = { ...card("web/b", "running"), last_activity_unix_secs: 500 };
    expect(sortCards([stale, fresh, twin]).map((c) => c.qualified_handle)).toEqual([
      "web/b",
      "web/c",
      "web/a",
    ]);

    const first = { ...card("web/a", "running"), last_activity_unix_secs: 100 };
    const second = { ...card("web/b", "running"), last_activity_unix_secs: 200 };
    const initial = sortCards([first, second]).map((c) => c.qualified_handle);
    expect(initial).toEqual(["web/b", "web/a"]);
    const leapA = { ...card("web/a", "running"), last_activity_unix_secs: 900 };
    const leapB = { ...card("web/b", "running"), last_activity_unix_secs: 300 };
    expect(sortCards([leapA, leapB], initial).map((c) => c.qualified_handle)).toEqual([
      "web/b",
      "web/a",
    ]);
  });

  it.each([
    [
      "reorders when a card crosses Active and Idle",
      ["web/a", "web/b"],
      [
        { ...card("web/a", "idle"), last_activity_unix_secs: 900 },
        { ...card("web/b", "running"), last_activity_unix_secs: 100 },
      ],
      ["web/b", "web/a"],
    ],
    [
      "keeps relative order when active tasks flip between running and waiting",
      ["web/a", "web/b"],
      [card("web/a", "waiting"), card("web/b", "running")],
      ["web/a", "web/b"],
    ],
    [
      "moves a card to the idle band when status becomes idle despite previous order",
      ["web/b", "web/a"],
      [card("web/a", "idle"), card("web/b", "running")],
      ["web/b", "web/a"],
    ],
  ] as const)("%s", (_label, prev, input, expected) => {
    expect(sortCards([...input], [...prev]).map((c) => c.qualified_handle)).toEqual([...expected]);
  });

  it("1634 freeze keeps known cards in previous order and places new cards at their normal slot", () => {
    const prev = ["web/a", "web/b"];
    expect(
      sortCards([card("web/a", "idle"), card("web/b", "running"), card("web/n", "running")], prev, {
        freeze: true,
      }).map((c) => c.qualified_handle),
    ).toEqual(["web/a", "web/n", "web/b"]);
  });

  const cards = [card("web/a", "idle"), card("api/b", "idle")];
  it("returns all cards when no project is selected", () => {
    expect(filterByProject(cards, null)).toHaveLength(2);
  });
  it("filters by explicit repo identity", () => {
    expect(filterByProject(cards, "web").map((c) => c.qualified_handle)).toEqual(["web/a"]);
  });

  it.each([
    ["running", { tone: "running", label: "Running" }],
    ["error", { tone: "error", label: "Error" }],
    ["unknown", { tone: "unknown", label: "Unknown" }],
    ["wat", { tone: "idle", label: "Idle" }],
  ] as const)("statusMeta %#", (status, meta) => expect(statusMeta(status)).toEqual(meta));

  it.each([
    [
      { ...card("web/a", "running"), status_explanation: "Agent working" },
      { tone: "running", label: "Agent working" },
    ],
    [
      { ...card("web/a", "idle"), attention: "review" as const },
      { tone: "done", label: "Ready for review" },
    ],
    [card("web/a", "running"), { tone: "running", label: "Working" }],
    [card("web/b", "waiting"), { tone: "waiting", label: "Waiting" }],
    [card("web/c", "error"), { tone: "error", label: "Error" }],
    [card("web/a", "idle"), { tone: "idle", label: null }],
    [card("web/b", "unknown"), { tone: "unknown", label: null }],
  ] as const)("taskRowStatus %#", (task, meta) => expect(taskRowStatus(task)).toEqual(meta));

  const now = 1_700_000_000;
  it.each([
    [now - 30, "now"],
    [now - 120, "2m ago"],
    [now - 3 * 3600, "3h ago"],
    [now - 2 * 86400, "2d ago"],
    [now + 60, "now"],
    [0, "—"],
  ] as const)("relativeTime %#", (secs, label) => expect(relativeTime(secs, now)).toBe(label));

  it.each([
    [42, "42s"],
    [3 * 60 + 5, "3m"],
    [3661, "1h 1m"],
  ] as const)("formatDuration %#", (seconds, label) => expect(formatDuration(seconds)).toBe(label));
});