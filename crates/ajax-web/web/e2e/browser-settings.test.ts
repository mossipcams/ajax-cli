import { expect, test } from "@playwright/test";
import { mockFetch } from "./fixtures";

const BROWSER_HASH = "#/browser";

type BrowserPost = { path: string; body: unknown };

const browserPosts = (page: import("@playwright/test").Page) =>
  page.evaluate(() => (window as unknown as { __browserPosts: BrowserPost[] }).__browserPosts ?? []);

test("browser settings confirm mode, reset profile, and open browser", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });

  await mockFetch(page, {
    "/api/browser/settings": { mode: "headless", viewport: "mobile" },
  });

  await page.addInitScript(() => {
    const posts: BrowserPost[] = [];
    Object.defineProperty(window, "__browserPosts", { value: posts, configurable: true });
    const current = globalThis.fetch.bind(globalThis);
    globalThis.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url =
        typeof input === "string" ? input
        : input instanceof URL ? input.href
        : (input as Request).url;
      const path = new URL(url, "http://localhost").pathname;
      const method = (
        init?.method ??
        (typeof Request !== "undefined" && input instanceof Request ? input.method : "GET")
      ).toUpperCase();
      if (path === "/api/browser/settings" && method === "POST") {
        const body = typeof init?.body === "string" ? JSON.parse(init.body) : {};
        posts.push({ path, body });
        return new Response(JSON.stringify({ mode: "headed", viewport: "mobile" }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (path === "/api/browser/reset-profile" && method === "POST") {
        posts.push({ path, body: {} });
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      return current(input, init);
    };
  });

  await page.goto("/app.html#/settings");

  const section = page.getByTestId("browser-settings");
  await expect(section).toBeVisible({ timeout: 10_000 });
  await expect(section.getByRole("heading", { name: "Browser" })).toBeVisible();

  await section.getByTestId("browser-settings-mode-headed").click();
  await expect(section.getByText("This will reload open tabs")).toBeVisible();
  await section.getByTestId("browser-settings-confirm").click();

  await expect
    .poll(() =>
      browserPosts(page).then((entries) =>
        entries.some(
          (entry) =>
            entry.path === "/api/browser/settings" &&
            (entry.body as { mode?: string }).mode === "headed",
        ),
      ),
    )
    .toBe(true);

  await section.getByTestId("browser-settings-reset").click();
  await expect(section.getByText("Signs you out of every site")).toBeVisible();
  await section.getByRole("button", { name: "Confirm" }).click();

  await expect
    .poll(() =>
      browserPosts(page).then((entries) =>
        entries.some((entry) => entry.path === "/api/browser/reset-profile"),
      ),
    )
    .toBe(true);

  await section.getByTestId("browser-settings-open").click();
  await expect.poll(() => page.evaluate(() => window.location.hash)).toBe(BROWSER_HASH);
});