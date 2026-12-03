import { expect, test } from "@playwright/test";
import { mockFetch, DETAIL_FIXTURE } from "./fixtures";

test("global browser shows mode line, tabs, take over, and navigate", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockFetch(page, {
    __detail__: { ...DETAIL_FIXTURE, session_capable: true },
  });

  const received: { type: string; url?: string }[] = [];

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
                title: "Task",
                active: false,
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
        socket.send(JSON.stringify({ type: "lock", holder: "agent" }));
        return;
      }
      if (type === "take") {
        socket.send(JSON.stringify({ type: "lock", holder: "user", handle: "@global" }));
      }
    });
  });

  await page.goto("/app.html#/browser");

  await expect(page.getByTestId("browser-mode-line")).toContainText("Headless · Mobile", {
    timeout: 10_000,
  });
  await expect(page.getByTestId("browser-all-tabs")).toContainText("Global");
  await expect(page.getByTestId("browser-all-tabs")).toContainText("web/fix-login");

  await page.getByTestId("browser-take-over").click();
  await expect.poll(() => received.some((m) => m.type === "take")).toBe(true);
  await expect(page.getByTestId("browser-address")).toBeEnabled({ timeout: 10_000 });

  await page.getByTestId("browser-address").fill("example.com");
  await page.getByTestId("browser-address-go").click();

  await expect
    .poll(() =>
      received.some((m) => m.type === "navigate" && m.url === "https://example.com"),
    )
    .toBe(true);
});

const MINIMAL_JPEG = Buffer.from(
  "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAv/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIQAxAAAAGeAP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAQUCf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQMBAT8Bf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQIBAT8Bf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEABj8Cf//EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAT8hf//Z",
  "base64",
);