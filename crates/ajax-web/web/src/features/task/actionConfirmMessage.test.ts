import { describe, it, expect } from "vitest";
import { buildActionConfirmMessage, buildDropConfirmMessage } from "./actionConfirmMessage";

const drop = {
  action: "drop",
  label: "Drop",
  destructive: true,
  confirmation_required: true,
} as const;

describe("actionConfirmMessage", () => {
  it("#1831 warns on unpushed commits and uncommitted work for Drop", () => {
    expect(buildDropConfirmMessage("demo/x", { unpushed_commits: 1 })).toBe(
      "Drop demo/x? 1 unpushed commit will be deleted.",
    );
    expect(buildDropConfirmMessage("demo/x", { unpushed_commits: 2 })).toBe(
      "Drop demo/x? 2 unpushed commits will be deleted.",
    );
    expect(buildDropConfirmMessage("demo/x", { dirty: true })).toBe(
      "Drop demo/x? uncommitted changes will be deleted.",
    );
    expect(buildDropConfirmMessage("demo/x", { unpushed_commits: 1, dirty: true })).toBe(
      "Drop demo/x? 1 unpushed commit will be deleted; uncommitted changes will be deleted.",
    );
  });

  it("keeps a plain confirm when git is clean or unknown", () => {
    expect(buildDropConfirmMessage("web/a", null)).toBe("Confirm Drop for web/a?");
    expect(buildDropConfirmMessage("web/a", { unpushed_commits: 0, dirty: false })).toBe(
      "Confirm Drop for web/a?",
    );
    expect(buildActionConfirmMessage(drop, "web/x", null)).toBe("Confirm Drop for web/x?");
  });

  it("leaves non-drop destructive confirms unchanged", () => {
    const repair = {
      action: "repair",
      label: "Repair",
      destructive: false,
      confirmation_required: true,
    } as const;
    expect(buildActionConfirmMessage(repair, "web/x", { unpushed_commits: 3 })).toBe(
      "Confirm Repair for web/x?",
    );
  });
});