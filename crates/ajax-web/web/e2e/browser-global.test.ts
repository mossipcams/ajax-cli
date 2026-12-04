import { expect, test } from "@playwright/test";
import { mockFetch, emulateCoarsePointer, sessionSnapshotJson, sessionEventJson } from "./fixtures";

test("global browser fills viewport, navigates localhost, and shows errors", async ({ page }) => {
  await page.setViewportSize({ width: 393, height: 852 });
  await emulateCoarsePointer(page);
  await mockFetch(page);

  const received: { type: string; url?: string; phase?: string; x?: number; y?: number }[] = [];

  let taskCreatePosts = 0;
  page.on("request", (request) => {
    const pathname = new URL(request.url()).pathname;
    if (/^\/api\/tasks\/?$/.test(pathname) && request.method() === "POST") {
      taskCreatePosts += 1;
    }
  });
  const sendLiveTabPayload = (socket: { send: (data: string | Buffer) => void }) => {
    socket.send(
      JSON.stringify({
        type: "all_tabs",
        tabs: [
          {
            id: "g1",
            url: "https://global.example",
            title: "Global",
            active: true,
            owner: "@global",
          },
          {
            id: "t1",
            url: "https://task.example",
            title: "Task page",
            active: true,
            owner: "web/fix-login",
          },
        ],
      }),
    );
    socket.send(
      JSON.stringify({
        type: "tabs",
        tabs: [
          {
            id: "g1",
            url: "https://global.example",
            title: "Global",
            active: true,
          },
        ],
      }),
    );
    socket.send(
      JSON.stringify({
        type: "viewport",
        width: 390,
        height: 844,
      }),
    );
    socket.send(MINIMAL_JPEG);
  };

  await page.routeWebSocket(/\/api\/browser$/, (socket) => {
    socket.onMessage((message) => {
      if (typeof message !== "string") return;
      let payload: Record<string, unknown>;
      try {
        payload = JSON.parse(message) as Record<string, unknown>;
      } catch {
        return;
      }
      const type = payload.type as string | undefined;
      received.push({
        type: type ?? "",
        url: payload.url as string | undefined,
        phase: payload.phase as string | undefined,
        x: payload.x as number | undefined,
        y: payload.y as number | undefined,
      });
      if (type === "hello") {
        socket.send(JSON.stringify({ type: "mode", mode: "headless", viewport: "mobile" }));
        return;
      }
      if (type === "take") {
        socket.send(JSON.stringify({ type: "lock", holder: "user", handle: "@global" }));
        sendLiveTabPayload(socket);
        return;
      }
      if (type === "navigate") {
        socket.send(JSON.stringify({ type: "error", message: "Navigation blocked" }));
        socket.send(
          JSON.stringify({
            type: "tabs",
            tabs: [{ id: "g1", url: "https://global.example", title: "Global", active: true }],
          }),
        );
      }
    });
  });

  const chatSocketUrls: string[] = [];
  const chatPrompts: string[] = [];
  await page.routeWebSocket(/\/api\/browser\/chat\//, (socket) => {
    chatSocketUrls.push(socket.url());
    socket.send(sessionSnapshotJson({ cursor: 0, model: "auto", turnState: "idle" }));
    socket.onMessage((message) => {
      if (typeof message !== "string") return;
      let event: Record<string, unknown>;
      try {
        event = JSON.parse(message) as Record<string, unknown>;
      } catch {
        return;
      }
      if (event.type === "prompt" && typeof event.text === "string") {
        chatPrompts.push(event.text);
        socket.send(
          sessionEventJson(0, { type: "prompt_accepted", clientMessageId: event.clientMessageId }),
        );
      }
    });
  });

  await page.goto("/app.html#/browser");

  await expect(page.locator(".cockpit-chrome")).toHaveCount(0);
  await expect(page.locator(".bottom-nav")).toHaveCount(0);

  await expect(page.getByTestId("browser-mode-line")).toContainText("Headless · Mobile", {
    timeout: 10_000,
  });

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

  await expect(page.getByTestId("browser-address")).toBeEnabled();
  await page.getByTestId("browser-address").evaluate((el) => {
    const input = el as HTMLInputElement;
    input.value = "localhost:3000/login";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await expect(page.getByTestId("browser-address")).toHaveValue("localhost:3000/login");
  await page.getByTestId("browser-address").press("Enter");

  await expect.poll(() => received.some((m) => m.type === "take")).toBe(true);
  await expect
    .poll(() =>
      received.some((m) => m.type === "navigate" && m.url === "http://localhost:3000/login"),
    )
    .toBe(true);

  const touchCanvas = page.getByTestId("browser-canvas");
  const touchBox = await touchCanvas.boundingBox();
  expect(touchBox).not.toBeNull();
  await page.mouse.click(touchBox!.x + touchBox!.width / 2, touchBox!.y + touchBox!.height / 2);

  await expect
    .poll(() => received.some((m) => m.type === "touch" && m.phase === "start"))
    .toBe(true);
  await expect
    .poll(() => received.some((m) => m.type === "touch" && m.phase === "end"))
    .toBe(true);

  const touchStartIndex = received.findIndex((m) => m.type === "touch" && m.phase === "start");
  const touchEndIndex = received.findIndex((m) => m.type === "touch" && m.phase === "end");
  expect(touchStartIndex).toBeGreaterThanOrEqual(0);
  expect(touchEndIndex).toBeGreaterThan(touchStartIndex);
  for (const index of [touchStartIndex, touchEndIndex]) {
    expect(Number.isFinite(received[index].x)).toBe(true);
    expect(Number.isFinite(received[index].y)).toBe(true);
  }
  expect(received.some((m) => m.type === "tap")).toBe(false);

  const canvasHeight = await page.getByTestId("browser-canvas").evaluate((el) => el.offsetHeight);
  expect(canvasHeight).toBeGreaterThanOrEqual(560);

  await expect(page.getByTestId("browser-all-tabs")).toContainText("Global");
  await expect(page.getByTestId("browser-all-tabs")).toContainText("web/fix-login");

  await expect(page.getByTestId("browser-error")).toContainText("Navigation blocked");
  await page.waitForTimeout(500);
  await expect(page.getByTestId("browser-error")).toContainText("Navigation blocked");

  await page.getByTestId("browser-ask-agent").click();
  await expect(page.getByTestId("browser-ask-panel")).toBeVisible();
  await expect(page.locator(".browser-ask-tab")).toHaveCount(4);
  await page.locator(".browser-ask-tab", { hasText: "Claude" }).click();
  await page.waitForTimeout(250);
  expect(chatSocketUrls.length).toBe(0);

  await page.getByTestId("browser-ask-model").click();
  await expect(page.getByTestId("browser-ask-menu")).toBeVisible();
  await page.locator(".model-option", { hasText: "Cursor Grok 4.6" }).click();
  await expect(page.getByTestId("browser-ask-menu")).toBeHidden();
  await expect(page.getByTestId("browser-ask-model")).toContainText("Cursor Grok 4.6");

  await page.getByTestId("browser-ask-input").fill("Find a USB-C hub under $40");
  await page.getByTestId("browser-ask-send").click();

  await expect.poll(() => chatSocketUrls.length).toBeGreaterThan(0);
  const chatUrl = new URL(chatSocketUrls[0]);
  expect(chatUrl.pathname).toBe("/api/browser/chat/claude");
  expect(chatUrl.searchParams.has("model")).toBe(true);

  await expect(page.getByTestId("browser-chat")).toBeVisible();
  await expect(page.getByTestId("browser-chat").getByTestId("session-chat")).toBeVisible();
  await expect(page.getByTestId("browser-chat-head")).toContainText("Claude");
  await expect(page.getByTestId("browser-chat-head")).toContainText("Cursor Grok 4.6");

  await expect.poll(() => chatPrompts.length).toBe(1);
  expect(chatPrompts[0]).toBe("Find a USB-C hub under $40");

  const chatCanvasHeight = await page.getByTestId("browser-canvas").evaluate((el) => el.offsetHeight);
  expect(chatCanvasHeight).toBeGreaterThanOrEqual(240);
  const chatBox = await page.getByTestId("browser-chat").boundingBox();
  expect(chatBox).not.toBeNull();
  expect(chatBox!.y + chatBox!.height).toBeLessThanOrEqual(852);

  const chatOverflow = await page.evaluate(() => {
    const nodes = [document.documentElement, document.body, document.getElementById("app")].filter(
      Boolean,
    ) as HTMLElement[];
    return nodes.map((node) => node.scrollHeight - node.clientHeight);
  });
  for (const overflow of chatOverflow) {
    expect(overflow).toBeLessThanOrEqual(1);
  }

  await expect(page.getByTestId("browser-chat-change")).toContainText("New chat");
  await page.getByTestId("browser-chat-change").click();
  await expect(page.getByTestId("browser-ask-panel")).toBeVisible();

  await page.waitForTimeout(250);
  expect(taskCreatePosts).toBe(0);
});

const MINIMAL_JPEG = Buffer.from(
  "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAv/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIQAxAAAAGeAP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAQUCf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQMBAT8Bf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQIBAT8Bf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEABj8Cf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAT8hf//Z",
  "base64",
);