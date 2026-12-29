import { describe, expect, it } from "vitest";
import {
  isDiffPanTarget,
  isEdgeArmingExcluded,
  startPageGesture,
  type PageGestureStart,
} from "./pageGesture";

function gesture(overrides: Partial<PageGestureStart> = {}) {
  return startPageGesture({
    x: 100,
    y: 200,
    t: 0,
    width: 390,
    edge: false,
    canBack: true,
    canForward: true,
    ...overrides,
  });
}

describe("page gesture arming", () => {
  it("does not arm under 48px", () => {
    const g = gesture();
    expect(g.move(147, 200, 10)).toBeNull();
    expect(g.release(10)).toBeNull();
  });

  it("does not arm on a mostly vertical drag but a later horizontal move arms", () => {
    const g = gesture();
    expect(g.move(150, 250, 10)).toBeNull();
    expect(g.move(160, 210, 20)).toBe(0);
  });

  it("arms at 48px mid-screen", () => {
    const g = gesture();
    expect(g.move(148, 200, 10)).toBe(0);
  });

  it("offset is 0 on the arming move and tracks 1:1 after", () => {
    const g = gesture();
    expect(g.move(148, 200, 10)).toBe(0);
    expect(g.move(170, 200, 20)).toBe(22);
    expect(g.move(160, 200, 30)).toBe(12);
  });

  it("edge arms at 10px rightward", () => {
    const g = gesture({ edge: true });
    expect(g.move(110, 200, 10)).toBe(0);
  });

  it("edge still needs 48px leftward", () => {
    const g = gesture({ edge: true });
    expect(g.move(80, 200, 10)).toBeNull();
    expect(g.move(52, 200, 20)).toBe(0);
  });

  it("edge needs 48px after a 300ms hold", () => {
    const g = gesture({ edge: true });
    expect(g.move(120, 200, 300)).toBeNull();
    expect(g.move(148, 200, 310)).toBe(0);
  });

  it("edge drag still obeys the 1.15 ratio", () => {
    const g = gesture({ edge: true });
    expect(g.move(120, 220, 10)).toBeNull();
    expect(g.move(120, 210, 20)).toBe(0);
  });
});

describe("page gesture direction", () => {
  it("is null until armed and then stays the armed direction", () => {
    const g = gesture();
    expect(g.direction).toBeNull();
    expect(g.move(148, 200, 10)).toBe(0);
    expect(g.direction).toBe("back");
    expect(g.move(100, 200, 20)).toBe(-48);
    expect(g.direction).toBe("back");
    const left = gesture();
    expect(left.move(52, 200, 10)).toBe(0);
    expect(left.direction).toBe("forward");
  });
});

describe("page gesture release", () => {
  it("slow drag past half commits", () => {
    const g = gesture();
    expect(g.move(148, 200, 10)).toBe(0);
    let x = 148;
    for (let t = 70; x < 340; t += 60) {
      x += 10;
      g.move(x, 200, t);
    }
    expect(g.release(70 + 19 * 60)).toMatchObject({ commit: "back" });
  });

  it("exactly half does not commit", () => {
    const g = gesture();
    g.move(148, 200, 10);
    g.move(295, 200, 1000);
    expect(g.release(1000)).toMatchObject({ commit: null });
  });

  it("under half does not commit", () => {
    const g = gesture();
    g.move(148, 200, 10);
    g.move(294, 200, 1000);
    expect(g.release(1000)).toMatchObject({ commit: null });
  });

  it("short flick above 0.2 commits", () => {
    const g = gesture();
    g.move(148, 200, 10);
    g.move(170, 200, 20);
    expect(g.release(20)).toMatchObject({ commit: "back" });
  });

  it("arming move that is also the last move commits as a flick", () => {
    const g = gesture();
    g.move(148, 200, 10);
    expect(g.release(10)).toMatchObject({ commit: "back" });
  });

  it("backward flick past half cancels", () => {
    const g = gesture();
    g.move(148, 200, 10);
    g.move(310, 200, 1000);
    g.move(300, 200, 1010);
    expect(g.release(1010)).toMatchObject({ commit: null });
  });

  it("small backward drift at 85% commits", () => {
    const g = gesture();
    g.move(148, 200, 10);
    g.move(432, 200, 1000);
    g.move(431, 200, 1010);
    expect(g.release(1010)).toMatchObject({ commit: "back" });
  });

  it("rightward swipe flicked back past its origin cancels", () => {
    const g = gesture();
    g.move(148, 200, 10);
    g.move(200, 200, 1000);
    g.move(140, 200, 1010);
    expect(g.release(1010)).toMatchObject({ commit: null });
  });

  it("leftward swipe flicked back past its origin cancels", () => {
    const g = gesture();
    g.move(52, 200, 10);
    g.move(0, 200, 1000);
    g.move(60, 200, 1010);
    expect(g.release(1010)).toMatchObject({ commit: null });
  });

  it("canBack false never arms right", () => {
    const g = gesture({ canBack: false });
    expect(g.move(200, 200, 10)).toBeNull();
    expect(g.release(10)).toBeNull();
  });

  it("canForward false never arms left and returning past the origin clamps at offset 0", () => {
    const g = gesture({ canForward: false });
    expect(g.move(0, 200, 10)).toBeNull();
    expect(g.move(148, 200, 20)).toBe(0);
    expect(g.move(180, 200, 30)).toBe(32);
    expect(g.move(120, 200, 40)).toBe(0);
  });
});

describe("target helpers", () => {
  it("isEdgeArmingExcluded matches excluded targets", () => {
    expect(isEdgeArmingExcluded(document.createElement("input"))).toBe(true);
    expect(isEdgeArmingExcluded(document.createElement("textarea"))).toBe(
      true,
    );
    expect(isEdgeArmingExcluded(document.createElement("select"))).toBe(true);

    const editable = document.createElement("div");
    editable.setAttribute("contenteditable", "true");
    expect(isEdgeArmingExcluded(editable)).toBe(true);

    const terminal = document.createElement("div");
    terminal.className = "terminal-keys";
    const terminalChild = document.createElement("span");
    terminal.appendChild(terminalChild);
    expect(isEdgeArmingExcluded(terminalChild)).toBe(true);

    const panel = document.createElement("div");
    panel.className = "interact-panel";
    const row = document.createElement("div");
    row.className = "action-row";
    const rowChild = document.createElement("span");
    row.appendChild(rowChild);
    panel.appendChild(row);
    expect(isEdgeArmingExcluded(rowChild)).toBe(true);

    expect(isEdgeArmingExcluded(document.createElement("div"))).toBe(false);
    expect(isEdgeArmingExcluded(null)).toBe(false);
  });

  it("isDiffPanTarget matches diff targets", () => {
    for (const testid of ["diff-pr-strip", "diff-hunk", "diff-hunk-viewer"]) {
      const el = document.createElement("div");
      el.setAttribute("data-testid", testid);
      const child = document.createElement("span");
      el.appendChild(child);
      expect(isDiffPanTarget(child)).toBe(true);
    }
    const hunk = document.createElement("div");
    hunk.className = "diff-hunk";
    const hunkChild = document.createElement("span");
    hunk.appendChild(hunkChild);
    expect(isDiffPanTarget(hunkChild)).toBe(true);
    expect(isDiffPanTarget(document.createElement("div"))).toBe(false);
    expect(isDiffPanTarget(null)).toBe(false);
  });
});
