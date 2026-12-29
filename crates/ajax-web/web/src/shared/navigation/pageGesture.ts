import { releaseVelocity } from "../gestures/releaseVelocity";

export type PageDirection = "back" | "forward";

export interface PageGestureStart {
  x: number;
  y: number;
  t: number;
  width: number;
  edge: boolean;
  canBack: boolean;
  canForward: boolean;
}

export interface PageRelease {
  commit: PageDirection | null;
  direction: PageDirection;
  offset: number;
  velocity: number;
  distance: number;
  durationMs: number;
}

export interface PageGesture {
  readonly direction: PageDirection | null;
  move(x: number, y: number, t: number): number | null;
  release(t: number): PageRelease | null;
}

export const EDGE_ZONE_PX = 50;

export function isEdgeArmingExcluded(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) {
    return false;
  }
  return (
    target.closest("input") !== null ||
    target.closest("textarea") !== null ||
    target.closest("select") !== null ||
    target.closest("[contenteditable]") !== null ||
    target.closest(".terminal-keys") !== null ||
    target.closest(".interact-panel .action-row") !== null
  );
}

export function isDiffPanTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) {
    return false;
  }
  return (
    target.closest('[data-testid="diff-pr-strip"]') !== null ||
    target.closest('[data-testid="diff-hunk"]') !== null ||
    target.closest('[data-testid="diff-hunk-viewer"]') !== null ||
    target.closest(".diff-hunk") !== null
  );
}

export function startPageGesture(start: PageGestureStart): PageGesture {
  let armed = false;
  let direction: PageDirection = "back";
  let armedDirection: PageDirection | null = null;
  let armDx = 0;
  let lastOffset = 0;
  let maxAbsOffset = 0;
  let edgeWindowClosed = false;
  let samples: Array<{ t: number; x: number }> = [{ t: start.t, x: start.x }];

  function clampDx(dx: number): number {
    return Math.min(start.width, Math.max(-start.width, dx));
  }

  return {
    get direction(): PageDirection | null {
      return armedDirection;
    },
    move(x: number, y: number, t: number): number | null {
      samples = samples.filter((sample) => sample.t >= t - 100);
      samples.push({ t, x });

      const dx = x - start.x;
      const dy = y - start.y;

      if (!armed) {
        if (t - start.t >= 300) {
          edgeWindowClosed = true;
        }
        const threshold =
          start.edge && dx > 0 && !edgeWindowClosed ? 10 : 48;
        const directionAllowed =
          dx > 0 ? start.canBack : dx < 0 ? start.canForward : false;
        if (
          Math.abs(dx) >= threshold &&
          Math.abs(dx) > 1.15 * Math.abs(dy) &&
          directionAllowed
        ) {
          armed = true;
          direction = dx > 0 ? "back" : "forward";
          armedDirection = direction;
          armDx = clampDx(dx);
          lastOffset = 0;
          maxAbsOffset = 0;
          return 0;
        }
        return null;
      }

      let clampedDx = clampDx(dx);
      if (!start.canForward) {
        clampedDx = Math.max(clampedDx, armDx);
      }
      if (!start.canBack) {
        clampedDx = Math.min(clampedDx, armDx);
      }
      const offset = clampedDx - armDx;
      lastOffset = offset;
      maxAbsOffset = Math.max(maxAbsOffset, Math.abs(offset));
      return offset;
    },
    release(t: number): PageRelease | null {
      if (!armed) {
        return null;
      }
      const velocity = releaseVelocity(samples, t);
      const sign = direction === "back" ? 1 : -1;
      const toward = sign * velocity;
      const travel = sign * lastOffset;
      let commit: PageDirection | null = null;
      if (toward >= -0.2 && (toward > 0.2 || travel > start.width / 2)) {
        commit = direction;
      }
      return {
        commit,
        direction,
        offset: lastOffset,
        velocity,
        distance: Math.round(maxAbsOffset),
        durationMs: Math.round(t - start.t),
      };
    },
  };
}
