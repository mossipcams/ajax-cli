import { describe, it, expect } from "vitest";
import {
  assertCockpit,
  assertDetail,
  assertOperationResponse,
} from "@/shared/lib/contracts";

import cockpit from "@/fixtures/cockpit.json";
import taskDetail from "@/fixtures/task-detail.json";
import operation from "@/fixtures/operation.json";

describe("cockpit fixture", () => {
  it("passes boundary guard and projects only live cards", () => {
    const view = assertCockpit(cockpit);
    expect(view.cards).toHaveLength(1);
    const cardHandles = new Set(view.cards.map((card) => card.qualified_handle));
    const rawHandles = new Set(cockpit.cards.map((c) => c.qualified_handle));

    for (const card of view.cards) {
      expect(typeof card.repo).toBe("string");
      expect(card.repo.length).toBeGreaterThan(0);
      expect(card.qualified_handle.length).toBeGreaterThan(0);
      expect(card.title.length).toBeGreaterThan(0);
      expect(card.qualified_handle).not.toMatch(/removed|ghost|deleted/i);
      for (const action of card.actions) {
        expect((action as unknown as Record<string, unknown>).status).toBeUndefined();
      }
    }

    const drop = view.cards[0].actions.find((a) => a.action === "drop");
    expect(drop?.destructive).toBe(true);
    expect(drop?.confirmation_required).toBe(true);

    for (const item of view.inbox.items) {
      expect(cardHandles.has(item.task_handle)).toBe(true);
      expect(rawHandles.has(item.task_handle)).toBe(true);
      expect(item.task_handle).not.toMatch(/removed|ghost|deleted/i);
    }
  });
});

describe("task-detail fixture", () => {
  it("has required fields, labeled actions, and agent attempts", () => {
    const d = assertDetail(taskDetail);
    expect(typeof d.qualified_handle).toBe("string");
    expect(typeof d.repo).toBe("string");
    expect(typeof d.status).toBe("string");
    expect(Array.isArray(d.actions)).toBe(true);
    expect(typeof d.created_unix_secs).toBe("number");
    expect(typeof d.last_activity_unix_secs).toBe("number");
    for (const action of d.actions) {
      expect(action.label.length).toBeGreaterThan(0);
    }
    expect(Array.isArray(d.agent_attempts)).toBe(true);
    expect(d.agent_attempts[0].started_unix_secs).toBeTypeOf("number");
  });
});

describe("operation response fixture", () => {
  it("refreshed cockpit passes boundary guard and output is a string when present", () => {
    const resp = assertOperationResponse(operation);
    expect(resp.cockpit).toBeTruthy();
    expect(assertCockpit(resp.cockpit!).cards).toHaveLength(1);
    expect(resp.output == null || typeof resp.output === "string").toBe(true);
  });
});