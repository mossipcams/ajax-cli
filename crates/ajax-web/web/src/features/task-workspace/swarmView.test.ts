import { describe, it, expect } from "vitest";
import type { TaskRunView } from "@/shared/lib/api";
import {
  activeGroupCount,
  buildSwarmView,
  failureDetailIndex,
  swarmStripGroup,
  swarmStripLabel,
  swarmStripVisible,
  swarmSummaryLine,
} from "./swarmView";
import { sessionHash } from "@/shared/lib/routes";

const NOW = 1_700_000_000_000;

function run(overrides: Partial<TaskRunView> = {}): TaskRunView {
  return {
    run_id: "run-1",
    task_handle: "web/app",
    session_handle: "web/app~delegate",
    harness: "cursor",
    model: "auto",
    state: "completed",
    created_unix_ms: NOW - 60_000,
    updated_unix_ms: NOW - 30_000,
    artifacts: { prompt: "Implement the thing" },
    ...overrides,
  } as TaskRunView;
}

describe("buildSwarmView", () => {
  it("keeps the latest attempt per node and counts attempts", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "a1", group_id: "plan-1", node_key: "api", state: "failed", created_unix_ms: NOW - 50_000 }),
        run({ run_id: "a2", group_id: "plan-1", node_key: "api", state: "completed", created_unix_ms: NOW - 40_000 }),
        run({ run_id: "b1", group_id: "plan-1", node_key: "web", state: "failed", created_unix_ms: NOW - 45_000 }),
      ],
      NOW,
    );

    expect(view.groups).toHaveLength(1);
    const nodes = view.groups[0].nodes;
    expect(nodes.map((node) => node.key).sort()).toEqual(["api", "web"]);
    const api = nodes.find((node) => node.key === "api");
    expect(api?.stateLabel).toBe("Done");
    expect(api?.detail).toContain("Attempt 2");
    expect(view.groups[0]).toMatchObject({ done: 1, total: 2, failed: 1, running: 0, waiting: 0 });
    expect(view.summary).toEqual({ running: 0, waiting: 0, failed: 1, cancelled: 0, done: 1 });
  });

  it("marks a queued node waiting only while a dependency lacks a completed attempt", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "a1", group_id: "plan-1", node_key: "docs", state: "queued", depends_on: ["tests"] }),
        run({
          run_id: "b1",
          group_id: "plan-1",
          node_key: "tests",
          state: "queued",
          depends_on: ["probe"],
        }),
        run({ run_id: "c1", group_id: "plan-1", node_key: "probe", state: "completed" }),
      ],
      NOW,
    );

    const nodes = new Map(view.groups[0].nodes.map((node) => [node.key, node]));
    expect(nodes.get("tests")?.stateLabel).toBe("Queued");
    expect(nodes.get("docs")?.stateLabel).toBe("Waiting");
    expect(nodes.get("docs")?.detail).toContain("After tests");
    expect(nodes.get("tests")?.detail.some((part) => part.startsWith("After"))).toBe(false);
    expect(view.summary.waiting).toBe(1);
  });

  it("treats a dependency with only a failed latest attempt as unmet", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "a1", group_id: "plan-1", node_key: "docs", state: "queued", depends_on: ["tests"] }),
        run({ run_id: "b1", group_id: "plan-1", node_key: "tests", state: "failed" }),
      ],
      NOW,
    );

    const docs = view.groups[0].nodes.find((node) => node.key === "docs");
    expect(docs?.stateLabel).toBe("Waiting");
    expect(view.summary.waiting).toBe(1);
  });

  it("counts apply conflicts as failures", () => {
    const view = buildSwarmView(
      [
        run({
          run_id: "a1",
          group_id: "plan-1",
          node_key: "api",
          state: "completed",
          apply_state: "conflict",
          artifacts: { prompt: "x", apply: { conflict_files: ["a.ts", "b.ts"] } },
        }),
        run({
          run_id: "b1",
          group_id: "plan-1",
          node_key: "web",
          state: "completed",
          apply_state: "applied",
          artifacts: { prompt: "y", apply: { files: ["c.ts", "d.ts", "e.ts"] } },
        }),
      ],
      NOW,
    );

    const nodes = new Map(view.groups[0].nodes.map((node) => [node.key, node]));
    expect(nodes.get("api")?.stateLabel).toBe("Conflict");
    expect(nodes.get("api")?.tone).toBe("error");
    expect(nodes.get("api")?.detail).toContain("Conflict in 2 files");
    expect(nodes.get("web")?.stateLabel).toBe("Done");
    expect(nodes.get("web")?.detail).toContain("Applied 3 files");
    expect(view.groups[0].failed).toBe(1);
    expect(view.groups[0].done).toBe(1);
  });

  it("orders nodes failed, running, waiting, queued, done, cancelled with created-time ties", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "d1", group_id: "plan-1", node_key: "done", state: "completed", created_unix_ms: NOW - 70_000 }),
        run({ run_id: "q1", group_id: "plan-1", node_key: "queued", state: "queued", created_unix_ms: NOW - 60_000 }),
        run({
          run_id: "w1",
          group_id: "plan-1",
          node_key: "waiting",
          state: "queued",
          depends_on: ["pending"],
          created_unix_ms: NOW - 55_000,
        }),
        run({ run_id: "c1", group_id: "plan-1", node_key: "cancelled", state: "cancelled", created_unix_ms: NOW - 50_000 }),
        run({ run_id: "r1", group_id: "plan-1", node_key: "running", state: "running", created_unix_ms: NOW - 45_000 }),
        run({ run_id: "f2", group_id: "plan-1", node_key: "failed-b", state: "failed", created_unix_ms: NOW - 40_000 }),
        run({ run_id: "f1", group_id: "plan-1", node_key: "failed-a", state: "failed", created_unix_ms: NOW - 42_000 }),
      ],
      NOW,
    );

    expect(view.groups[0].nodes.map((node) => node.key)).toEqual([
      "failed-a",
      "failed-b",
      "running",
      "waiting",
      "queued",
      "done",
      "cancelled",
    ]);
  });

  it("builds detail parts in the documented order", () => {
    const view = buildSwarmView(
      [
        run({
          run_id: "a1",
          group_id: "plan-1",
          node_key: "api",
          harness: "codex",
          model: "openai/gpt-5",
          state: "running",
          access: "read-only",
          updated_unix_ms: NOW - 4 * 60_000,
          artifacts: {
            prompt: "x",
            verify: { exit: 101, timed_out: false, tail: "" },
          },
        }),
      ],
      NOW,
    );

    expect(view.groups[0].nodes[0].detail).toEqual([
      "codex gpt-5",
      "Read-only",
      "4m",
      "Verify failed (101)",
    ]);
    expect(failureDetailIndex(view.groups[0].nodes[0].detail)).toBe(3);
  });
  it("hides placeholder model aliases like current in the detail line", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "a1", group_id: "plan-1", node_key: "api", harness: "pi", model: "anthropic/current", state: "running" }),
        run({ run_id: "b1", group_id: "plan-1", node_key: "web", harness: "codex", model: "gpt-5", state: "running" }),
      ],
      NOW,
    );

    const details = new Map(view.groups[0].nodes.map((node) => [node.key, node.detail[0]]));
    expect(details.get("api")).toBe("pi");
    expect(details.get("web")).toBe("codex gpt-5");
  });

  it("says Verify passed and Verify timed out", () => {
    const view = buildSwarmView(
      [
        run({
          run_id: "a1",
          group_id: "plan-1",
          node_key: "ok",
          state: "completed",
          artifacts: { prompt: "x", verify: { exit: 0, timed_out: false } },
        }),
        run({
          run_id: "b1",
          group_id: "plan-1",
          node_key: "slow",
          state: "completed",
          artifacts: { prompt: "x", verify: { exit: null, timed_out: true } },
        }),
      ],
      NOW,
    );

    const details = view.groups[0].nodes.map((node) => node.detail.join(" · "));
    expect(details).toContain("cursor · Verify passed");
    expect(details).toContain("cursor · Verify timed out");
  });

  it("labels nodes by node_key or the first prompt line and links the session", () => {
    const long = `${"x".repeat(80)}\nsecond line`;
    const view = buildSwarmView(
      [
        run({ run_id: "a1", node_key: "api", session_handle: "web/app~a" }),
        run({ run_id: "a2", session_handle: "web/app~b", artifacts: { prompt: long } }),
      ],
      NOW,
    );

    expect(view.groups).toHaveLength(0);
    expect(view.others[0].label).toBe("api");
    expect(view.others[0].href).toBe(sessionHash("web/app~a"));
    expect(view.others[1].label).toHaveLength(60);
    expect(view.others[1].href).toBe(sessionHash("web/app~b"));
  });

  it("titles groups from a run's group_title and falls back to the group id", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "a1", group_id: "plan-1", node_key: "api", group_title: "Fix login" }),
        run({ run_id: "a2", group_id: "plan-1", node_key: "web", group_title: "Fix login" }),
        run({ run_id: "b1", group_id: "plan-2", node_key: "api", group_title: "  " }),
        run({ run_id: "c1", group_id: "plan-3", node_key: "api", group_title: null }),
      ],
      NOW,
    );

    const titles = new Map(view.groups.map((group) => [group.id, group.title]));
    expect(titles.get("plan-1")).toBe("Fix login");
    expect(titles.get("plan-2")).toBe("plan-2");
    expect(titles.get("plan-3")).toBe("plan-3");
    expect(swarmStripLabel(view.groups.find((group) => group.id === "plan-1") ?? null, view.summary)).toContain(
      "Fix login: 2 of 2 done",
    );
  });

  it("sorts groups by most recent activity and standalone runs newest first", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "old", group_id: "plan-old", node_key: "a", updated_unix_ms: NOW - 90_000 }),
        run({ run_id: "new", group_id: "plan-new", node_key: "a", updated_unix_ms: NOW - 10_000 }),
        run({ run_id: "s1", created_unix_ms: NOW - 5_000 }),
        run({ run_id: "s2", created_unix_ms: NOW - 1_000 }),
      ],
      NOW,
    );

    expect(view.groups.map((group) => group.id)).toEqual(["plan-new", "plan-old"]);
    expect(view.others.map((node) => node.key)).toEqual(["s2", "s1"]);
  });
});

describe("swarm summary text", () => {
  it("joins non-zero parts and falls back to the settled line", () => {
    expect(swarmSummaryLine({ running: 2, waiting: 1, failed: 1, cancelled: 0, done: 3 })).toBe(
      "2 running · 1 waiting · 1 failed · 3 done",
    );
    expect(swarmSummaryLine({ running: 0, waiting: 1, failed: 0, cancelled: 0, done: 0 })).toBe(
      "1 waiting",
    );
    expect(swarmSummaryLine({ running: 0, waiting: 0, failed: 0, cancelled: 0, done: 0 })).toBe(
      "No active delegates",
    );
  });

  it("counts cancelled runs between failures and done", () => {
    const view = buildSwarmView(
      [
        run({ run_id: "f1", group_id: "plan-1", node_key: "failed", state: "failed" }),
        run({ run_id: "c1", group_id: "plan-1", node_key: "cancel-a", state: "cancelled" }),
        run({ run_id: "c2", group_id: "plan-1", node_key: "cancel-b", state: "cancelled" }),
        run({ run_id: "d1", group_id: "plan-1", node_key: "done-a", state: "completed" }),
        run({ run_id: "d2", group_id: "plan-1", node_key: "done-b", state: "completed" }),
      ],
      NOW,
    );

    expect(view.summary).toEqual({ running: 0, waiting: 0, failed: 1, cancelled: 2, done: 2 });
    expect(swarmSummaryLine(view.summary)).toBe("1 failed · 2 cancelled · 2 done");
  });
});

describe("swarm strip view", () => {
  const active = buildSwarmView(
    [
      run({ run_id: "a1", group_id: "plan-1", node_key: "api", state: "running" }),
      run({ run_id: "a2", group_id: "plan-1", node_key: "web", state: "completed" }),
      run({ run_id: "b1", group_id: "plan-2", node_key: "api", state: "queued" }),
    ],
    NOW,
  );

  it("prefers the group with running or waiting nodes", () => {
    expect(swarmStripGroup(active)?.id).toBe("plan-1");
    expect(activeGroupCount(active)).toBe(2);
  });

  it("shows the most recently updated failed group when no group is active", () => {
    const settled = buildSwarmView(
      [
        run({ run_id: "old", group_id: "plan-old", node_key: "fix", state: "failed", updated_unix_ms: NOW - 90_000 }),
        run({ run_id: "newer", group_id: "plan-new", node_key: "fix", state: "completed", updated_unix_ms: NOW - 10_000 }),
        run({ run_id: "older", group_id: "plan-failed-old", node_key: "fix", state: "failed", updated_unix_ms: NOW - 120_000 }),
      ],
      NOW,
    );

    expect(swarmStripGroup(settled)?.id).toBe("plan-old");
    expect(swarmStripLabel(swarmStripGroup(settled), settled.summary)).toContain("0 of 1 done");
  });

  it("falls back to the most recently updated group when none failed", () => {
    const settled = buildSwarmView(
      [
        run({ run_id: "old", group_id: "plan-old", node_key: "a", state: "completed", updated_unix_ms: NOW - 90_000 }),
        run({ run_id: "new", group_id: "plan-new", node_key: "a", state: "completed", updated_unix_ms: NOW - 10_000 }),
      ],
      NOW,
    );

    expect(swarmStripGroup(settled)?.id).toBe("plan-new");
  });

  it("stays visible while a run is pending and for ten minutes after a group settles", () => {
    const settled = buildSwarmView(
      [run({ run_id: "a1", group_id: "plan-1", node_key: "api", state: "completed", updated_unix_ms: NOW - 60_000 })],
      NOW,
    );

    expect(swarmStripVisible(active, NOW)).toBe(true);
    expect(swarmStripVisible(settled, NOW)).toBe(true);
    expect(swarmStripVisible(settled, NOW + 10 * 60_000 + 1)).toBe(false);
  });

  it("labels the strip with the shown group and its counts", () => {
    const group = swarmStripGroup(active);
    expect(swarmStripLabel(group, active.summary)).toContain("plan-1: 1 of 2 done");
    expect(swarmStripLabel(null, active.summary)).toBe("Delegates: 1 running · 1 done");
  });
});
