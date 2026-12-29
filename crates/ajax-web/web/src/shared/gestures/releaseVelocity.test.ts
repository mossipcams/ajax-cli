import { describe, expect, it } from "vitest";
import { releaseVelocity } from "./releaseVelocity";

describe("releaseVelocity", () => {
  it("returns 0 with fewer than two samples", () => {
    expect(releaseVelocity([], 100)).toBe(0);
    expect(releaseVelocity([{ t: 10, x: 50 }], 100)).toBe(0);
  });

  it("uses only the last 100ms", () => {
    expect(
      releaseVelocity(
        [
          { t: 0, x: 0 },
          { t: 50, x: 50 },
          { t: 200, x: 60 },
          { t: 210, x: 70 },
        ],
        210,
      ),
    ).toBe(1);
  });

  it("returns 0 after a pause before lifting", () => {
    expect(
      releaseVelocity(
        [
          { t: 0, x: 0 },
          { t: 10, x: 50 },
        ],
        200,
      ),
    ).toBe(0);
  });

  it("is signed", () => {
    expect(
      releaseVelocity(
        [
          { t: 0, x: 100 },
          { t: 10, x: 80 },
        ],
        10,
      ),
    ).toBe(-2);
  });

  it("floors the time delta at 1ms", () => {
    expect(
      releaseVelocity(
        [
          { t: 10, x: 0 },
          { t: 10, x: 50 },
        ],
        10,
      ),
    ).toBe(50);
  });
});
