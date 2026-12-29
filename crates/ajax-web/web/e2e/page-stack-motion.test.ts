import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  DETAIL_FIXTURE,
  mockFetch,
  mockTerminalWebSocket,
  sessionEventJson,
  sessionSnapshotJson,
  type SessionServerEvent,
} from "./fixtures";

const TASK_ROUTE = "/app.html#/t/web%2Ffix-login";
const SESSION_ROUTE = "/app.html#/session/web%2Ffix-login";

type TranslateSample = { t: number; x: number | null };
type RectSample = { t: number; rect: { left: number; top: number; width: number } | null };

type TranslateSamplerEntry = { samples: TranslateSample[]; raf: number };
type RectSamplerEntry = { samples: RectSample[]; raf: number };

type PageMotionStore = {
  translate?: Record<string, TranslateSamplerEntry>;
  rect?: Record<string, RectSamplerEntry>;
};

async function startTranslateSampler(page: Page, testId: string): Promise<string> {
  return page.evaluate((id) => {
    const store = (globalThis as unknown as { __pageStackMotion?: PageMotionStore })
      .__pageStackMotion ?? {};
    store.translate ??= {};
    const key = `translate-${id}-${Math.random().toString(36).slice(2)}`;
    const entry: TranslateSamplerEntry = { samples: [], raf: 0 };
    store.translate[key] = entry;
    const tick = () => {
      const element = document.querySelector(`[data-testid="${id}"]`);
      if (!element) {
        entry.samples.push({ t: performance.now(), x: null });
      } else {
        const rect = element.getBoundingClientRect();
        entry.samples.push({ t: performance.now(), x: rect.width === 0 ? null : rect.left });
      }
      entry.raf = requestAnimationFrame(tick);
    };
    entry.raf = requestAnimationFrame(tick);
    (globalThis as unknown as { __pageStackMotion?: PageMotionStore }).__pageStackMotion = store;
    return key;
  }, testId);
}

async function peekTranslateSampler(page: Page, key: string): Promise<number> {
  return page.evaluate((samplerKey) => {
    const store = (globalThis as unknown as { __pageStackMotion?: PageMotionStore })
      .__pageStackMotion;
    return store?.translate?.[samplerKey]?.samples.length ?? 0;
  }, key);
}

async function stopTranslateSampler(page: Page, key: string): Promise<TranslateSample[]> {
  return page.evaluate((samplerKey) => {
    const store = (globalThis as unknown as { __pageStackMotion?: PageMotionStore })
      .__pageStackMotion;
    const entry = store?.translate?.[samplerKey];
    if (!entry) return [];
    cancelAnimationFrame(entry.raf);
    delete store?.translate?.[samplerKey];
    return entry.samples;
  }, key);
}

async function startRectSampler(page: Page, testId: string): Promise<string> {
  return page.evaluate((id) => {
    const store = (globalThis as unknown as { __pageStackMotion?: PageMotionStore })
      .__pageStackMotion ?? {};
    store.rect ??= {};
    const key = `rect-${id}-${Math.random().toString(36).slice(2)}`;
    const entry: RectSamplerEntry = { samples: [], raf: 0 };
    store.rect[key] = entry;
    const tick = () => {
      const element = document.querySelector(`[data-testid="${id}"]`);
      if (!element) {
        entry.samples.push({ t: performance.now(), rect: null });
      } else {
        const rect = element.getBoundingClientRect();
        entry.samples.push({
          t: performance.now(),
          rect: { left: rect.left, top: rect.top, width: rect.width },
        });
      }
      entry.raf = requestAnimationFrame(tick);
    };
    entry.raf = requestAnimationFrame(tick);
    (globalThis as unknown as { __pageStackMotion?: PageMotionStore }).__pageStackMotion = store;
    return key;
  }, testId);
}

async function stopRectSampler(page: Page, key: string): Promise<RectSample[]> {
  return page.evaluate((samplerKey) => {
    const store = (globalThis as unknown as { __pageStackMotion?: PageMotionStore })
      .__pageStackMotion;
    const entry = store?.rect?.[samplerKey];
    if (!entry) return [];
    cancelAnimationFrame(entry.raf);
    delete store?.rect?.[samplerKey];
    return entry.samples;
  }, key);
}

async function waitForRectSamples(page: Page, key: string, spanMs = 800): Promise<void> {
  await page.waitForFunction(
    (args) => {
      const store = (globalThis as unknown as { __pageStackMotion?: PageMotionStore })
        .__pageStackMotion;
      const measured = (store?.rect?.[args.key]?.samples ?? []).filter(
        (sample) => sample.rect !== null,
      );
      if (measured.length < 2) return false;
      return measured[measured.length - 1].t - measured[0].t >= args.spanMs;
    },
    { key, spanMs },
    { timeout: 8_000 },
  );
}

async function dispatchTouch(
  locator: Locator,
  type: string,
  clientX: number,
  clientY: number,
): Promise<void> {
  await locator.evaluate((element, args) => {
    const event = new Event(args.type, { bubbles: true, cancelable: true });
    Object.defineProperty(event, "touches", {
      value: [{ clientX: args.clientX, clientY: args.clientY }],
    });
    Object.defineProperty(event, "changedTouches", {
      value: [{ clientX: args.clientX, clientY: args.clientY }],
    });
    element.dispatchEvent(event);
    return new Promise<void>((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
    });
  }, { type, clientX, clientY });
}

async function dragTo(
  locator: Locator,
  fromX: number,
  toX: number,
  y: number,
): Promise<void> {
  await dispatchTouch(locator, "touchstart", fromX, y);
  const sign = Math.sign(toX - fromX);
  if (sign === 0) return;
  const first = fromX + sign * 60;
  const points: number[] = [];
  if ((toX - fromX) * sign <= 60) {
    points.push(toX);
  } else {
    for (let index = 0; index <= 4; index += 1) {
      points.push(first + ((toX - first) * index) / 4);
    }
  }
  for (const point of points) {
    await dispatchTouch(locator, "touchmove", point, y);
  }
}

async function releaseTouch(locator: Locator, clientX: number, y: number): Promise<void> {
  await dispatchTouch(locator, "touchend", clientX, y);
}

async function centerY(page: Page, testId: string, fallback = 400): Promise<number> {
  const box = await page.getByTestId(testId).boundingBox().catch(() => null);
  return box ? box.y + box.height / 2 : fallback;
}

async function openTerminalTask(page: Page): Promise<void> {
  await mockFetch(page);
  await mockTerminalWebSocket(page);
  await page.goto(TASK_ROUTE);
  await expect(page.getByTestId("task-detail")).toBeVisible({ timeout: 10_000 });
}

async function openChat(page: Page): Promise<void> {
  await mockFetch(page, {
    __detail__: { ...DETAIL_FIXTURE, agent: "Cursor", session_capable: true },
  });
  await page.addInitScript(() => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "true");
  });
  let cursor = 0;
  const send = (socket: { send: (data: string) => void }, event: SessionServerEvent) =>
    socket.send(sessionEventJson(cursor++, event));
  await page.routeWebSocket(/\/api\/tasks\/.*\/session/, (socket) => {
    socket.send(sessionSnapshotJson({ cursor, model: "auto", turnState: "idle" }));
    socket.onMessage((message) => {
      if (typeof message !== "string" || JSON.parse(message).type !== "prompt") return;
      send(socket, { type: "message", role: "user", text: "Show the change" });
      send(socket, {
        type: "message",
        role: "agent",
        text: Array.from({ length: 30 }, (_, index) => `Paragraph ${index} of the answer.`).join("\n\n"),
      });
      send(socket, { type: "turn_end", stopReason: "end_turn" });
    });
  });
  await page.goto(SESSION_ROUTE);
  await page.getByLabel("Message").fill("Show the change");
  await page.getByLabel("Message").press("Enter");
  await expect(page.getByTestId("session-message-agent")).toBeVisible({ timeout: 10_000 });
}

async function assertBelowDuringDrag(page: Page): Promise<void> {
  const below = page.getByTestId("page-stack-below");
  await expect(below).toBeVisible({ timeout: 2_000 });
  const x = await below.evaluate(
    (element) => new DOMMatrixReadOnly(getComputedStyle(element).transform).m41,
  );
  expect(x).toBeGreaterThan(-117);
  expect(x).toBeLessThan(0);
}

async function assertNoPageMotionAtRest(page: Page): Promise<void> {
  await expect
    .poll(() => page.evaluate(() => document.querySelectorAll("[data-page-motion]").length))
    .toBe(0);
}

function assertNoJump(samples: RectSample[], direction: "forward" | "back"): void {
  const measured = samples.filter(
    (sample): sample is RectSample & { rect: { left: number; top: number; width: number } } =>
      sample.rect !== null,
  );
  expect(measured.length).toBeGreaterThan(0);
  const first = measured[0].rect;
  for (const sample of measured) {
    expect(Math.abs(sample.rect.top - first.top)).toBeLessThanOrEqual(1);
    expect(Math.abs(sample.rect.width - first.width)).toBeLessThanOrEqual(1);
  }
  for (let index = 1; index < measured.length; index += 1) {
    if (direction === "forward") {
      expect(measured[index].rect.left).toBeLessThanOrEqual(measured[index - 1].rect.left + 1);
    } else {
      expect(measured[index].rect.left).toBeGreaterThanOrEqual(measured[index - 1].rect.left - 1);
    }
  }
  const finalSample = measured[measured.length - 1];
  const earlierCandidates = measured.filter((sample) => sample.t <= finalSample.t - 300);
  expect(earlierCandidates.length).toBeGreaterThan(0);
  const earlierSample = earlierCandidates[earlierCandidates.length - 1];
  expect(Math.abs(finalSample.rect.left - earlierSample.rect.left)).toBeLessThanOrEqual(1);
}

test.beforeEach(async ({ page }, testInfo) => {
  test.skip(testInfo.project.name !== "mobile-webkit", "touch regression");
  await page.setViewportSize({ width: 390, height: 844 });
});

test("task back swipe reveals the page below and settles monotonically", async ({ page }) => {
  await openTerminalTask(page);
  const dragTarget = page.getByTestId("task-detail");
  const y = await centerY(page, "mobile-chrome-header");
  const samplerKey = await startTranslateSampler(page, "task-detail");
  await dragTo(dragTarget, 4, 340, y);
  await assertBelowDuringDrag(page);
  const releasedAtIndex = await peekTranslateSampler(page, samplerKey);
  await releaseTouch(dragTarget, 340, y);
  await expect(dragTarget).toHaveCount(0, { timeout: 8_000 });
  const samples = await stopTranslateSampler(page, samplerKey);
  const afterRelease = samples
    .slice(releasedAtIndex)
    .filter((sample): sample is TranslateSample & { x: number } => sample.x !== null);
  expect(afterRelease.length).toBeGreaterThan(0);
  for (let index = 1; index < afterRelease.length; index += 1) {
    expect(afterRelease[index].x).toBeGreaterThanOrEqual(afterRelease[index - 1].x - 1);
  }
  await expect(
    page.locator('[data-testid="route-scroll"] [data-testid="outlet-dashboard"]'),
  ).toBeVisible({ timeout: 8_000 });
});

test("chat back swipe reveals the page below and settles monotonically", async ({ page }) => {
  await openChat(page);
  const dragTarget = page.getByTestId("session-message-agent");
  const y = await centerY(page, "session-message-agent");
  const samplerKey = await startTranslateSampler(page, "session-chat");
  await dragTo(dragTarget, 4, 340, y);
  await assertBelowDuringDrag(page);
  const releasedAtIndex = await peekTranslateSampler(page, samplerKey);
  await releaseTouch(dragTarget, 340, y);
  await expect(page.getByTestId("session-chat")).toHaveCount(0, { timeout: 8_000 });
  const samples = await stopTranslateSampler(page, samplerKey);
  const afterRelease = samples
    .slice(releasedAtIndex)
    .filter((sample): sample is TranslateSample & { x: number } => sample.x !== null);
  expect(afterRelease.length).toBeGreaterThan(0);
  for (let index = 1; index < afterRelease.length; index += 1) {
    expect(afterRelease[index].x).toBeGreaterThanOrEqual(afterRelease[index - 1].x - 1);
  }
  await expect(
    page.locator('[data-testid="route-scroll"] [data-testid="outlet-dashboard"]'),
  ).toBeVisible({ timeout: 8_000 });
});

test("early back swipe release returns to rest without navigating", async ({ page }) => {
  await openTerminalTask(page);
  const dragTarget = page.getByTestId("task-detail");
  const y = await centerY(page, "mobile-chrome-header");
  const hashBefore = new URL(page.url()).hash;
  await dragTo(dragTarget, 4, 80, y);
  await page.waitForTimeout(200);
  await releaseTouch(dragTarget, 80, y);
  await expect
    .poll(() =>
      dragTarget.evaluate(
        (element) => new DOMMatrixReadOnly(getComputedStyle(element).transform).m41,
      ),
    )
    .toBe(0);
  expect(new URL(page.url()).hash).toBe(hashBefore);
  await expect(page.getByTestId("page-stack-below")).toHaveCount(0);
});

test("terminal task swipe left attaches the diff outlet before the finger lifts", async ({ page }) => {
  await openTerminalTask(page);
  const header = page.getByTestId("mobile-chrome-header");
  const box = await header.boundingBox();
  if (!box) throw new Error("header missing box");
  const y = box.y + box.height / 2;
  await dragTo(header, 340, 60, y);
  await expect(page.getByTestId("outlet-diff")).toHaveCount(1, { timeout: 2_000 });
  await releaseTouch(header, 60, y);
  await expect.poll(() => new URL(page.url()).hash).toMatch(/\/diff$/);
});

test("swipe left from task to diff lands without a jump", async ({ page }) => {
  await openTerminalTask(page);
  const header = page.getByTestId("mobile-chrome-header");
  const box = await header.boundingBox();
  if (!box) throw new Error("header missing box");
  const y = box.y + box.height / 2;
  await dragTo(header, 340, 60, y);
  const samplerKey = await startRectSampler(page, "diff-review");
  await releaseTouch(header, 60, y);
  await expect.poll(() => new URL(page.url()).hash).toMatch(/\/diff$/);
  await expect(page.getByTestId("diff-review")).toBeVisible({ timeout: 8_000 });
  await waitForRectSamples(page, samplerKey);
  const samples = await stopRectSampler(page, samplerKey);
  assertNoJump(samples, "forward");
});

test("back swipe from diff to task lands without a jump", async ({ page }) => {
  await openTerminalTask(page);
  const header = page.getByTestId("mobile-chrome-header");
  const headerBox = await header.boundingBox();
  if (!headerBox) throw new Error("header missing box");
  const headerY = headerBox.y + headerBox.height / 2;
  await dragTo(header, 340, 60, headerY);
  await releaseTouch(header, 60, headerY);
  await expect(page.getByTestId("outlet-diff")).toBeVisible({ timeout: 8_000 });
  await expect.poll(() => new URL(page.url()).hash).toMatch(/\/diff$/);
  const dragTarget = page.getByTestId("diff-review-header");
  const y = await centerY(page, "diff-review-header");
  await dragTo(dragTarget, 4, 340, y);
  const samplerKey = await startRectSampler(page, "task-detail");
  await releaseTouch(dragTarget, 340, y);
  await expect.poll(() => new URL(page.url()).hash).toBe("#/t/web%2Ffix-login");
  await expect(page.getByTestId("task-detail")).toBeVisible({ timeout: 8_000 });
  await waitForRectSamples(page, samplerKey);
  const samples = await stopRectSampler(page, samplerKey);
  assertNoJump(samples, "back");
});

test("alternating task and diff swipes keep working and leave no motion state at rest", async ({
  page,
}) => {
  await openTerminalTask(page);
  for (let cycle = 0; cycle < 3; cycle += 1) {
    const header = page.getByTestId("mobile-chrome-header");
    const headerBox = await header.boundingBox();
    if (!headerBox) throw new Error("header missing box");
    const headerY = headerBox.y + headerBox.height / 2;
    await dragTo(header, 340, 60, headerY);
    await releaseTouch(header, 60, headerY);
    await expect(page.getByTestId("outlet-diff")).toBeVisible({ timeout: 8_000 });
    await expect.poll(() => new URL(page.url()).hash).toMatch(/\/diff$/);
    await assertNoPageMotionAtRest(page);
    const dragTarget = page.getByTestId("diff-review-header");
    const y = await centerY(page, "diff-review-header");
    await dragTo(dragTarget, 4, 340, y);
    await releaseTouch(dragTarget, 340, y);
    await expect(page.getByTestId("task-detail")).toBeVisible({ timeout: 8_000 });
    await expect.poll(() => new URL(page.url()).hash).toBe("#/t/web%2Ffix-login");
    await assertNoPageMotionAtRest(page);
  }
});
