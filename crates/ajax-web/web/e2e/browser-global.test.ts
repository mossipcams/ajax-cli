import { expect, test } from "@playwright/test";
import { mockFetch, emulateCoarsePointer } from "./fixtures";

test("global browser fills viewport, navigates localhost, and shows errors", async ({ page }) => {
  await page.setViewportSize({ width: 393, height: 852 });
  await emulateCoarsePointer(page);
  await mockFetch(page);

  const received: { type: string; url?: string }[] = [];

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
      received.push({ type: type ?? "", url: payload.url as string | undefined });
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

  const canvasHeight = await page.getByTestId("browser-canvas").evaluate((el) => el.offsetHeight);
  expect(canvasHeight).toBeGreaterThanOrEqual(560);

  await expect(page.getByTestId("browser-all-tabs")).toContainText("Global");
  await expect(page.getByTestId("browser-all-tabs")).toContainText("web/fix-login");

  await expect(page.getByTestId("browser-error")).toContainText("Navigation blocked");
  await page.waitForTimeout(500);
  await expect(page.getByTestId("browser-error")).toContainText("Navigation blocked");

  await page.getByTestId("browser-ask-agent").click();
  await expect(page.locator("#new-task-title-input")).toBeVisible();
});

const MINIMAL_JPEG = Buffer.from(
  "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAv/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIQAxAAAAGeAP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAQUCf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQMBAT8Bf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQIBAT8Bf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEABj8Cf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAT8hf//Z",
  "base64",
);