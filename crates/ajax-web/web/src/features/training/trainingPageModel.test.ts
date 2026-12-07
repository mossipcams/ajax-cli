import { describe, expect, it } from "vitest";
import {
  evalEtaSeconds,
  finishClock,
  finishLabel,
  formatElapsed,
  formatEta,
  lossSeries,
  parseStartedMs,
  rowsEtaSeconds,
  stepsPerMinute,
} from "./trainingPageModel";

describe("formatEta and formatElapsed", () => {
  const now = Date.parse("2026-01-15T12:00:00Z");

  it.each([[36000, "~10 h"], [36300, "~10 h 5 min"], [300, "~5 min"], [20, "~20s"]] as const)(
    "formatEta formats %i seconds as %s",
    (seconds, expected) => {
      expect(formatEta(seconds)).toBe(expected);
    },
  );

  it("formatElapsed formats hours and minutes", () => {
    const started = new Date(now - (2 * 3600 + 5 * 60) * 1000).toISOString();
    expect(formatElapsed(started, now)).toBe("2 h 5 min");
  });

  it.each([["recent", new Date(now - 3000).toISOString()], ["garbage", "garbage"]] as const)(
    "formatElapsed %s returns null",
    (_l, started) => {
      expect(formatElapsed(started, now)).toBeNull();
    },
  );
});

describe("lossSeries", () => {
  it.each([
    [
      "dict-style logs in line order",
      [
        "{'loss': 0.9, 'grad_norm': 0.8, 'epoch': 0.1}",
        "noise without a number",
        '{"loss": 0.5523, "learning_rate": 1.8e-4}',
      ],
      [0.9, 0.5523],
    ],
    [
      "ignores eval_loss and train_loss keys",
      ["{'eval_loss': 0.31}", "{'train_loss': 0.42}", "{'loss': 0.6}"],
      [0.6],
    ],
    [
      "exponent forms",
      ["{'loss': 1.2e-3}", "{'loss': 5E+1}", "{'loss': 2.5e0}"],
      [0.0012, 50, 2.5],
    ],
    [
      "quoted loss values",
      ["{'loss': '0.001363', 'grad_norm': '1.961'}", "{'eval_loss': '0.009804'}"],
      [0.001363],
    ],
  ])("%s", (_label, lines, expected) => {
    expect(lossSeries(lines)).toEqual(expected);
  });

  it("returns an empty array when no line matches", () => {
    expect(lossSeries([])).toEqual([]);
    expect(lossSeries(["Step 3 of 10", "{'grad_norm': 0.81}"])).toEqual([]);
    expect(lossSeries(["{'loss': nan}", "{'loss': None}", "loss: 0.4"])).toEqual([]);
  });
});

describe("stepsPerMinute", () => {
  const now = Date.parse("2026-01-15T12:00:00Z");
  const tenMinAgo = new Date(now - 10 * 60 * 1000).toISOString();

  it("divides steps by elapsed minutes and parses compact timestamps (#1523)", () => {
    expect(stepsPerMinute(1200, tenMinAgo, now)).toBeCloseTo(120);
    expect(stepsPerMinute(100, "20261029T143355", Date.parse("2026-10-29T14:35:35Z"))).toBeCloseTo(60);
  });

  it.each([
    ["missing started", 100, null],
    ["invalid start", 100, "garbage"],
    ["under 60 seconds", 100, new Date(now - 59_000).toISOString()],
    ["step is 0", 0, tenMinAgo],
  ] as const)("%s returns null", (_label, step, started) => {
    expect(stepsPerMinute(step, started, now)).toBeNull();
  });
});

describe("parseStartedMs", () => {
  it("parses ISO and compact gpu-ctl timestamps and rejects garbage", () => {
    expect(parseStartedMs("2026-01-15T12:00:00Z")).toBe(Date.parse("2026-01-15T12:00:00Z"));
    expect(parseStartedMs("20261029T143355")).toBe(Date.parse("2026-10-29T14:33:55Z"));
    for (const value of [null, "", "garbage", "2026-13-99T99:99:99Z"]) {
      expect(parseStartedMs(value)).toBeNull();
    }
  });
});

describe("finishClock", () => {
  const now = Date.parse("2026-01-15T12:00:00Z");

  it("returns distinct local finish labels and null when eta is absent", () => {
    const soon = finishClock(600, now);
    const later = finishClock(7200, now);
    expect(soon).toBeTruthy();
    expect(later).toBeTruthy();
    expect(soon).not.toBe(later);
    expect(finishLabel(60, now)).toBe(finishClock(60, now));

    const tomorrow = new Date(now);
    tomorrow.setDate(tomorrow.getDate() + 1);
    tomorrow.setHours(8, 0, 0, 0);
    const etaT = (tomorrow.getTime() - now) / 1000;
    expect(finishLabel(etaT, now)).toBe(`tomorrow ${finishClock(etaT, now)}`);

    const weekdayTarget = new Date(now);
    weekdayTarget.setDate(weekdayTarget.getDate() + 3);
    weekdayTarget.setHours(9, 0, 0, 0);
    const etaW = (weekdayTarget.getTime() - now) / 1000;
    const weekday = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][weekdayTarget.getDay()];
    expect(finishLabel(etaW, now)).toBe(`${weekday} ${finishClock(etaW, now)}`);

    expect(finishClock(null, now)).toBeNull();
    expect(finishClock(Number.NaN, now)).toBeNull();
    expect(finishLabel(null, now)).toBeNull();
    expect(finishLabel(Number.NaN, now)).toBeNull();
  });
});

describe("formatElapsed compact started timestamps (#1523)", () => {
  it("parses the compact gpu-ctl started timestamp instead of Date.parse", () => {
    expect(formatElapsed("20261029T143355", Date.parse("2026-10-29T14:44:55Z"))).toBe("11 min");
  });
});

describe("evalEtaSeconds", () => {
  const entry = (done: number, labels = 4, elapsedS: number | null = 120) => ({
    checkpoint_label: "ckpt",
    group: "grp",
    current: null,
    labels: Array.from({ length: labels }, (_, i) => `label-${i}`),
    done: Array.from({ length: done }, (_, i) => `label-${i}`),
    elapsed_s: elapsedS,
  });

  it("returns the max remaining seconds or null when no entry qualifies", () => {
    expect(evalEtaSeconds([entry(2, 4, 120), entry(3, 6, 30)])).toBe(120);
    expect(evalEtaSeconds([])).toBeNull();
    expect(evalEtaSeconds([entry(0), entry(2, 4, 0), entry(2, 4, null)])).toBeNull();
  });
});

describe("rowsEtaSeconds", () => {
  const t0 = Date.parse("2026-01-15T12:00:00Z");
  const sample = { rows: 100, atMs: t0 };
  const later = { rows: 400, atMs: t0 + 60_000 };

  it("divides remaining rows by the observed rate", () => {
    expect(rowsEtaSeconds(sample, later, 1000)).toBe(120);
  });

  it.each([
    ["null target", later, null],
    ["rows unchanged", { rows: 400, atMs: t0 }, 1000],
    ["rows decreased", { rows: 500, atMs: t0 }, 1000],
    ["samples under 60s apart", { rows: 400, atMs: t0 + 59_000 }, 1000],
  ] as const)("%s returns null", (_label, end, target) => {
    expect(rowsEtaSeconds(sample, end, target)).toBeNull();
  });
});