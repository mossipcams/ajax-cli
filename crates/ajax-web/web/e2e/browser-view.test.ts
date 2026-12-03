import { test, expect } from "@playwright/test";
import {
  mockFetch,
  DETAIL_FIXTURE,
  sessionEventJson,
  sessionSnapshotJson,
  type SessionServerEvent,
} from "./fixtures";

const TASK_HASH = "#/t/web%2Ffix-login";

const MINIMAL_JPEG = Buffer.from(
  "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAv/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIQAxAAAAGeAP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAQUCf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQMBAT8Bf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQIBAT8Bf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEABj8Cf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAT8hf//Z",
  "base64",
);

// eslint-disable-next-line no-empty-pattern -- Playwright beforeEach fixture contract
test.beforeEach(({}, testInfo) => {
  test.skip(testInfo.project.name !== "mobile-webkit", "browser view acceptance is mobile-webkit only");
});

test("browser route receives hello, renders a frame, and returns to the task page", async ({
  page,
}) => {
  await page.setViewportSize({ width: 393, height: 852 });
  await mockFetch(page, {
    __detail__: { ...DETAIL_FIXTURE, session_capable: true },
  });
  await page.addInitScript(() => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "false");
  });

  let hello: { width?: number; height?: number } | null = null;
  let ackCount = 0;
  let frameSent = false;

  await page.routeWebSocket(/\/api\/tasks\/.*\/session/, (socket) => {
    socket.send(sessionSnapshotJson({ cursor: 0, turnState: "idle" }));
  });

  await page.routeWebSocket(/\/api\/tasks\/.*\/browser/, (socket) => {
    socket.onMessage((message) => {
      if (typeof message !== "string") return;
      const payload = JSON.parse(message) as { type?: string; width?: number; height?: number };
      if (payload.type === "hello") {
        hello = payload;
        if (!frameSent) {
          frameSent = true;
          socket.send(
            JSON.stringify({
              type: "tabs",
              tabs: [
                {
                  id: "tab-1",
                  url: "https://example.com/docs",
                  title: "Example",
                  active: true,
                },
              ],
            }),
          );
          socket.send(MINIMAL_JPEG);
        }
      }
      if (payload.type === "ack") {
        ackCount += 1;
      }
    });
  });

  await page.goto("/app.html#/t/web%2Ffix-login/browser");

  await expect(page.getByTestId("task-browser-panel")).toBeVisible({ timeout: 10_000 });

  await expect.poll(() => hello).not.toBeNull();
  expect(hello!.width).toBeGreaterThan(0);
  expect(hello!.height).toBeGreaterThan(0);

  await expect(page.getByTestId("browser-strip-label")).toHaveText("Agent driving · example.com", {
    timeout: 10_000,
  });

  await expect.poll(() => ackCount).toBe(1);

  const paneBox = await page.getByTestId("browser-view-wrap").boundingBox();
  const stripBox = await page.getByTestId("browser-interact-strip").boundingBox();
  expect(paneBox).not.toBeNull();
  expect(stripBox).not.toBeNull();
  expect(paneBox!.height).toBeGreaterThan(200);
  expect(stripBox!.y + stripBox!.height).toBeLessThanOrEqual(852);

  await expect(page.locator(".cockpit-chrome")).toHaveCount(0);
  await expect(page.locator(".bottom-nav")).toHaveCount(0);

  const chatRegion = page.getByTestId("browser-chat");
  await expect(chatRegion).toBeVisible({ timeout: 10_000 });
  await expect(chatRegion.getByTestId("session-chat")).toBeVisible();

  const chatBox = await chatRegion.boundingBox();
  expect(chatBox).not.toBeNull();
  expect(stripBox!.y + stripBox!.height).toBeLessThanOrEqual(chatBox!.y + 1);
  expect(chatBox!.y + chatBox!.height).toBeLessThanOrEqual(852);

  let canvasHeight = await page.getByTestId("browser-canvas").evaluate((el) => el.offsetHeight);
  expect(canvasHeight).toBeGreaterThanOrEqual(240);

  const scrollOverflow = await page.evaluate(() => {
    const nodes = [document.documentElement, document.body, document.getElementById("app")].filter(
      Boolean,
    ) as HTMLElement[];
    return nodes.map((node) => node.scrollHeight - node.clientHeight);
  });
  for (const overflow of scrollOverflow) {
    expect(overflow).toBeLessThanOrEqual(1);
  }

  await page.getByTestId("browser-chat-toggle").click();
  await expect(chatRegion).toHaveCount(0);
  canvasHeight = await page.getByTestId("browser-canvas").evaluate((el) => el.offsetHeight);
  expect(canvasHeight).toBeGreaterThanOrEqual(560);

  const back = page.getByTestId("browser-done");
  await back.click();

  await expect.poll(() => page.evaluate(() => window.location.hash)).toBe(TASK_HASH);
  await expect(page.getByTestId("outlet-task")).toBeVisible({ timeout: 10_000 });
});

async function topmostAt(
  page: import("@playwright/test").Page,
  testId: string,
): Promise<boolean> {
  const box = await page.getByTestId(testId).boundingBox();
  if (!box) return false;
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  return page.evaluate(
    ({ cx, cy, id }) => {
      const hit = document.elementFromPoint(cx, cy);
      return hit?.closest(`[data-testid="${id}"]`) !== null;
    },
    { cx: x, cy: y, id: testId },
  );
}

test("session tool-card viewer covers the screen and browsing head shows the host", async ({
  page,
}) => {
  await page.setViewportSize({ width: 393, height: 852 });
  await mockFetch(page, {
    __detail__: { ...DETAIL_FIXTURE, session_capable: true },
  });
  await page.addInitScript(() => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "true");
  });

  await page.route(/\/api\/tasks\/.*\/browser\/frames\/.*/, async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "image/jpeg",
      body: MINIMAL_JPEG,
    });
  });

  let nextCursor = 0;
  const events: SessionServerEvent[] = [
    { type: "message", role: "user", text: "Open the docs page" },
    {
      type: "tool_call",
      callId: "nav-1",
      title: "mcp__ajax_browser__browser_navigate",
      kind: "fetch",
      status: "completed",
      locations: [],
      content: [
        {
          type: "text",
          text: "url: https://example.com/docs\ntitle: Docs\nframe: 7",
        },
      ],
    },
    {
      type: "tool_call",
      callId: "click-1",
      title: "mcp__ajax_browser__browser_click",
      kind: "fetch",
      status: "in_progress",
      locations: [],
      content: [],
    },
  ];

  await page.routeWebSocket(/\/api\/tasks\/.*\/session/, (socket) => {
    socket.send(sessionSnapshotJson({ cursor: nextCursor, turnState: "busy" }));
    for (const event of events) {
      socket.send(sessionEventJson(nextCursor++, event));
    }
  });

  await page.goto("/app.html#/session/web%2Ffix-login");
  await expect(page.getByTestId("session-chat")).toBeVisible({ timeout: 10_000 });

  await expect(page.getByTestId("session-head-browsing")).toHaveText("Browsing example.com…", {
    timeout: 10_000,
  });

  const turnWork = page.getByTestId("session-turn-work");
  if ((await turnWork.getAttribute("data-expanded")) !== "true") {
    await page.getByTestId("session-turn-work-summary").click();
  }
  await expect(turnWork).toHaveAttribute("data-expanded", "true");

  await page.getByTestId("session-toolcard-thumb").click();

  const close = page.getByTestId("browser-frame-viewer-close");
  const live = page.getByTestId("browser-frame-viewer-live");
  await expect(close).toBeVisible();
  await expect(live).toBeVisible();

  const viewport = page.viewportSize() ?? { width: 390, height: 844 };
  for (const btn of [close, live]) {
    const box = await btn.boundingBox();
    expect(box).not.toBeNull();
    expect(box!.y).toBeGreaterThanOrEqual(0);
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.y + box!.height).toBeLessThanOrEqual(viewport.height);
    expect(box!.x + box!.width).toBeLessThanOrEqual(viewport.width);
  }

  expect(await topmostAt(page, "browser-frame-viewer-close")).toBe(true);
  expect(await topmostAt(page, "browser-frame-viewer-live")).toBe(true);

  await close.click();
  await expect(page.getByTestId("browser-frame-viewer")).toHaveCount(0);
  await expect(page.getByTestId("session-toolcard-thumb")).toBeFocused();

  await page.getByTestId("session-toolcard-thumb").click();
  await live.click();
  await expect.poll(() => page.evaluate(() => window.location.hash)).toBe(
    "#/t/web%2Ffix-login/browser",
  );
});
