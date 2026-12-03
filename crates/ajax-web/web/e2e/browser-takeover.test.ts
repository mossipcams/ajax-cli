import { expect, test } from "@playwright/test";
import {
  mockFetch,
  DETAIL_FIXTURE,
  sessionEventJson,
  sessionSnapshotJson,
  type SessionServerEvent,
} from "./fixtures";

const TASK_HASH = "#/t/web%2Ffix-login";

test("browser help request survives turn end and opens the browser", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockFetch(page, {
    __detail__: { ...DETAIL_FIXTURE, session_capable: true },
  });
  await page.addInitScript(() => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "true");
  });

  const received: string[] = [];
  await page.routeWebSocket(/\/api\/tasks\/.*\/session/, (socket) => {
    socket.onMessage((message) => {
      if (typeof message === "string") received.push(message);
    });
    socket.send(sessionSnapshotJson({ cursor: 0, turnState: "idle" }));
    socket.send(sessionEventJson(0, { type: "prompt_accepted" } as SessionServerEvent));
    socket.send(
      sessionEventJson(1, {
        type: "permission_request",
        requestId: "ajax-browser:help:1",
        title: "Help in the browser",
        detail: "Log in to example.com",
      } as SessionServerEvent),
    );
    socket.send(sessionEventJson(2, { type: "turn_end" } as SessionServerEvent));
  });

  await page.goto("/app.html#/session/web%2Ffix-login");

  const decision = page.getByTestId("session-decision");
  await expect(decision).toBeVisible({ timeout: 10_000 });
  await expect(page.getByRole("button", { name: "Open browser" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Not now" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Approve" })).toHaveCount(0);

  await page.getByRole("button", { name: "Open browser" }).click();

  await expect
    .poll(() =>
      received.some((message) => {
        try {
          const payload = JSON.parse(message) as Record<string, unknown>;
          return JSON.stringify(payload).includes("ajax-browser:help:1") && payload.approved === true;
        } catch {
          return false;
        }
      }),
    )
    .toBe(true);

  await expect.poll(() => page.evaluate(() => window.location.hash)).toBe(`${TASK_HASH}/browser`);
});

test("take over, tap, type and release", async ({ page }) => {
  await page.setViewportSize({ width: 393, height: 852 });
  await mockFetch(page, {
    __detail__: { ...DETAIL_FIXTURE, session_capable: true },
  });
  await page.addInitScript(() => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "false");
  });

  let hello: { width?: number; height?: number } | null = null;
  let frameSent = false;
  const received: { type: string; x?: number; y?: number; text?: string; key?: string }[] = [];

  await page.routeWebSocket(/\/api\/tasks\/.*\/browser/, (socket) => {
    socket.onMessage((message) => {
      if (typeof message !== "string") return;
      let payload: Record<string, unknown>;
      try {
        payload = JSON.parse(message) as Record<string, unknown>;
      } catch {
        return;
      }
      const type = payload.type as string | undefined;
      if (type === "hello") {
        hello = payload as { width?: number; height?: number };
        socket.send(
          JSON.stringify({
            type: "viewport",
            width: hello!.width ?? 390,
            height: hello!.height ?? 844,
          }),
        );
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
        if (!frameSent) {
          frameSent = true;
          socket.send(JSON.stringify({ type: "lock", holder: "agent" }));
        }
        return;
      }
      if (type === "take") {
        received.push({ type });
        socket.send(JSON.stringify({ type: "lock", holder: "user", handle: "web/fix-login" }));
        return;
      }
      if (type === "tap") {
        received.push({ type, x: payload.x as number, y: payload.y as number });
        return;
      }
      if (type === "text") {
        received.push({ type, text: payload.text as string });
        return;
      }
      if (type === "key") {
        received.push({ type, key: payload.key as string });
        return;
      }
      if (type === "release") {
        received.push({ type });
        socket.send(JSON.stringify({ type: "lock", holder: "agent" }));
        return;
      }
    });
  });

  await page.goto("/app.html#/t/web%2Ffix-login/browser");

  await expect.poll(() => hello).not.toBeNull();

  await expect(page.locator(".cockpit-chrome")).toHaveCount(0);
  await expect(page.locator(".bottom-nav")).toHaveCount(0);

  await expect(page.getByTestId("browser-chat")).toBeVisible();
  await page.getByTestId("browser-chat-toggle").click();
  await expect(page.getByTestId("browser-chat")).toHaveCount(0);

  await expect
    .poll(() => page.getByTestId("browser-canvas").evaluate((el) => el.offsetHeight))
    .toBeGreaterThanOrEqual(560);
  const canvasHeight = await page.getByTestId("browser-canvas").evaluate((el) => el.offsetHeight);
  expect(canvasHeight).toBeGreaterThanOrEqual(560);

  const stripBox = await page.getByTestId("browser-interact-strip").boundingBox();
  expect(stripBox).not.toBeNull();
  expect(stripBox!.y + stripBox!.height).toBeLessThanOrEqual(852);

  const scrollOverflow = await page.evaluate(() => {
    const nodes = [document.documentElement, document.body, document.getElementById("app")].filter(
      Boolean,
    ) as HTMLElement[];
    return nodes.map((node) => node.scrollHeight - node.clientHeight);
  });
  for (const overflow of scrollOverflow) {
    expect(overflow).toBeLessThanOrEqual(1);
  }

  await expect(page.getByTestId("browser-strip-label")).toContainText("Agent driving", {
    timeout: 10_000,
  });
  const takeOver = page.getByTestId("browser-take-over");
  await expect(takeOver).toBeVisible();

  await takeOver.click();
  await expect.poll(() => received.some((m) => m.type === "take")).toBe(true);

  await expect(page.getByTestId("browser-strip-label")).toContainText("You're driving", {
    timeout: 10_000,
  });
  const release = page.getByTestId("browser-release");
  await expect(release).toBeVisible();

  const canvas = page.getByTestId("browser-canvas");
  const box = await canvas.boundingBox();
  expect(box).not.toBeNull();
  await canvas.click({ position: { x: box!.width / 2, y: box!.height / 2 } });

  await expect.poll(() => received.some((m) => m.type === "tap")).toBe(true);
  const tap = received.find((m) => m.type === "tap")!;
  expect(Number.isFinite(tap.x)).toBe(true);
  expect(Number.isFinite(tap.y)).toBe(true);
  const viewportWidth = hello!.width ?? 390;
  const viewportHeight = hello!.height ?? 844;
  expect(tap.x!).toBeGreaterThanOrEqual(0);
  expect(tap.x!).toBeLessThanOrEqual(viewportWidth);
  expect(tap.y!).toBeGreaterThanOrEqual(0);
  expect(tap.y!).toBeLessThanOrEqual(viewportHeight);

  await page.getByTestId("browser-keyboard").click();
  await page.keyboard.type("ab");
  await page.keyboard.press("Enter");

  await expect
    .poll(() =>
      received
        .filter((m) => m.type === "text")
        .map((m) => m.text ?? "")
        .join(""),
    )
    .toBe("ab");
  await expect.poll(() => received.some((m) => m.type === "key" && m.key === "Enter")).toBe(true);

  await release.click();
  await expect.poll(() => received.some((m) => m.type === "release")).toBe(true);
  await expect(page.getByTestId("browser-strip-label")).toContainText("Agent driving", {
    timeout: 10_000,
  });
});
const MINIMAL_JPEG = Buffer.from(
  "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAv/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIQAxAAAAGeAP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAQUCf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQMBAT8Bf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQIBAT8Bf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEABj8Cf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAT8hf//Z",
  "base64",
);
