import { describe, it, expect } from "vitest";
import {
  parseRoute,
  dashboardHash,
  projectHash,
  taskHash,
  taskDiffHash,
  settingsHash,
  sessionHash,
} from "./routes";

describe("routes", () => {
  it("parses cockpit hashes and formats routes", () => {
    const cases = [
      ["", { kind: "dashboard" }],
      ["#/", { kind: "dashboard" }],
      ["#/settings", { kind: "settings" }],
      ["#/session", { kind: "session" }],
      ["#/session/web%2Ffix-login", { kind: "session", handle: "web/fix-login" }],
      ["#/session/", { kind: "session" }],
      ["#/p/web", { kind: "project", project: "web" }],
      ["#/p/my%20repo", { kind: "project", project: "my repo" }],
      ["#/p/", { kind: "dashboard" }],
      ["#/t/web%2Ffix-login", { kind: "task", handle: "web/fix-login" }],
      ["#/t/web%2Ffix-login/diff", { kind: "diff", handle: "web/fix-login" }],
      ["#/t/web%2Ffix-login/diff?pr=12", { kind: "diff", handle: "web/fix-login", pr: 12 }],
      ["#/t/web%2Ffix-login/diff/?pr=12", { kind: "diff", handle: "web/fix-login", pr: 12 }],
      ["#/t/web%2Ffix-login/diff?pr=12abc", { kind: "diff", handle: "web/fix-login" }],
      ["#/t/web%2Ffix-login/diff?pr=999999999999999999999", { kind: "diff", handle: "web/fix-login" }],
      ["#/garbage", { kind: "dashboard" }],
      ["#810 slash-only task", "#/t//", { kind: "dashboard" }],
      ["#810 encoded slash task", "#/t/%2F", { kind: "dashboard" }],
      ["#810 whitespace task", "#/t/%20", { kind: "dashboard" }],
      ["#821 whitespace project", "#/p/%20", { kind: "dashboard" }],
      ["#821 multi whitespace project", "#/p/%20%20", { kind: "dashboard" }],
      ["#811 extra before diff", "#/t/web%2Ffix-login/extra/diff", { kind: "dashboard" }],
      ["#859 extra after diff", "#/t/web%2Ffix-login/diff/extra", { kind: "dashboard" }],
    ] as const;
    for (const row of cases) {
      const hash = row.length === 3 ? row[1] : row[0];
      const expected = row.length === 3 ? row[2] : row[1];
      expect(parseRoute(hash)).toEqual(expected);
    }
    expect(dashboardHash()).toBe("#/");
    expect(settingsHash()).toBe("#/settings");
    expect(projectHash("my repo")).toBe("#/p/my%20repo");
    expect(taskHash("web/fix-login")).toBe("#/t/web%2Ffix-login");
    expect(taskDiffHash("web/fix-login")).toBe("#/t/web%2Ffix-login/diff");
    expect(taskDiffHash("web/fix-login", 12)).toBe("#/t/web%2Ffix-login/diff?pr=12");
    expect(sessionHash()).toBe("#/session");
    expect(sessionHash("web/fix-login")).toBe("#/session/web%2Ffix-login");
  });
});