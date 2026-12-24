import { expect, test, type Page } from "@playwright/test";
import { DETAIL_FIXTURE, emulateCoarsePointer, mockFetch, sessionSnapshotJson } from "./fixtures";

const CHAT_HASH = "#/session/web%2Ffix-login";
const EXPIRED_KEY = "e2e.sign-in-expired";
const GUARD_KEY = "ajax.pwa.session-expiry-recovered";

async function openChatBehindEdgeSignIn(page: Page) {
  let expired = false;
  await emulateCoarsePointer(page);
  await mockFetch(page, {
    __detail__: { ...DETAIL_FIXTURE, session_capable: true, agent: "Cursor" },
  });
  await page.addInitScript((key) => {
    if (!localStorage.getItem("ajax.web.session.orchestrationChat")) {
      localStorage.setItem("ajax.web.session.orchestrationChat", "true");
    }
    const inner = globalThis.fetch;
    globalThis.fetch = (input, init) =>
      localStorage.getItem(key) ? Promise.resolve(new Response(null, { status: 401 })) : inner(input, init);
  }, EXPIRED_KEY);
  await page.routeWebSocket(/\/api\/tasks\/.*\/session/, (socket) => {
    socket.send(sessionSnapshotJson({ cursor: 0, model: "auto", turnState: "idle" }));
  });
  await page.route(
    (url) => url.pathname === "/app.html",
    (route) =>
      expired
        ? route.fulfill({
            contentType: "text/html",
            body: '<h1>Edge sign-in</h1><a href="/app.html">Continue</a>',
          })
        : route.continue(),
  );
  await page.goto(`/app.html${CHAT_HASH}`);
  await expect(page.getByTestId("session-chat")).toBeVisible();
  return {
    async expire() {
      expired = true;
      await page.evaluate((key) => {
        localStorage.setItem(key, "1");
        window.dispatchEvent(new Event("focus"));
      }, EXPIRED_KEY);
    },
    async signIn() {
      await expect(page.getByRole("heading", { name: "Edge sign-in" })).toBeVisible({ timeout: 12_000 });
      expired = false;
      await page.evaluate((key) => localStorage.removeItem(key), EXPIRED_KEY);
      await page.getByRole("link", { name: "Continue" }).click();
    },
  };
}

test("an expired sign-in in chat reaches the edge sign-in and returns to the same chat", async ({ page }) => {
  const edge = await openChatBehindEdgeSignIn(page);
  await edge.expire();
  await edge.signIn();
  await expect(page.getByTestId("session-chat")).toBeVisible();
  expect(new URL(page.url()).hash).toBe(CHAT_HASH);
  await expect(page.getByTestId("connection-status")).toHaveCount(0);
});

test("the chat sign-in button is easy to tap and returns to the same chat", async ({ page }) => {
  const edge = await openChatBehindEdgeSignIn(page);
  await page.evaluate((key) => sessionStorage.setItem(key, "1"), GUARD_KEY);
  await edge.expire();
  const button = page.getByRole("button", { name: "Sign-in expired. Tap to sign in." });
  await expect(button).toBeVisible({ timeout: 12_000 });
  expect((await button.boundingBox())?.height).toBeGreaterThanOrEqual(44);
  await button.tap();
  await edge.signIn();
  await expect(page.getByTestId("session-chat")).toBeVisible();
  expect(new URL(page.url()).hash).toBe(CHAT_HASH);
});
