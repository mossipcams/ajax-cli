import { test, expect, type Locator, type Page } from "@playwright/test";
import {
  COCKPIT_FIXTURE,
  LONG_SESSION_MODELS,
  mockFetch,
} from "./fixtures";

async function installClipboardSpy(page: Page) {
  await page.addInitScript(() => {
    const writes: string[] = [];
    Object.defineProperty(window, "__clipboardWrites", { value: writes, configurable: true });
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          writes.push(text);
        },
        readText: async () => "echo pasted",
      },
    });
  });
}
const clipboardWrites = (page: Page) =>
  page.evaluate(() => (window as unknown as { __clipboardWrites: string[] }).__clipboardWrites);

async function failCockpit(page: Page) {
  await page.addInitScript(() => {
    const orig = globalThis.fetch.bind(globalThis);
    globalThis.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
      const url =
        typeof input === "string" ? input
        : input instanceof URL ? input.href
        : (input as Request).url;
      if (url.includes("/api/cockpit")) throw new TypeError("Failed to fetch");
      return orig(input, init);
    };
  });
}

const dashboard = (page: Page) => page.locator("[data-testid='outlet-dashboard']");
const settings = (page: Page) => page.locator("[data-testid='outlet-settings']");
const resultPanel = (page: Page) => page.locator(".result-panel");


test("header Settings link opens the settings route", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html");
  await expect(page.getByText("web/fix-login")).toBeVisible({ timeout: 10_000 });

  await page.locator("button.settings-link").click();
  await expect(settings(page)).toBeVisible();
});

test("returning from settings reaches the dashboard route", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html#/settings");
  await expect(settings(page)).toBeVisible({ timeout: 10_000 });

  await page.evaluate(() => {
    window.location.hash = "#/";
  });
  await expect(dashboard(page)).toBeVisible();
});


test("task detail Back returns to the dashboard", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html#/t/web%2Ffix-login");
  await expect(page.locator("[data-outlet='task']")).toBeVisible({ timeout: 10_000 });

  await page.getByRole("button", { name: "← Back" }).click();
  await expect(dashboard(page)).toBeVisible();
});

test("task detail Copy buttons copy branch and worktree path", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await installClipboardSpy(page);
  await mockFetch(page);
  await page.goto("/app.html#/t/web%2Ffix-login");
  await expect(page.locator("[data-outlet='task']")).toBeVisible({ timeout: 10_000 });

  await page.getByTestId("task-details").click();
  const detailsSheet = page.getByTestId("task-details-sheet");
  await expect(detailsSheet).toBeVisible();
  const copyButtons = detailsSheet.locator(".meta-copy");
  await copyButtons.nth(0).click();
  await expect.poll(() => clipboardWrites(page)).toContain("ajax/fix-login");

  await copyButtons.nth(1).click();
  await expect.poll(() => clipboardWrites(page)).toContain("/repo/web/ajax-fix-login");
});


test("settings Back returns to the dashboard", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html#/settings");
  await expect(settings(page)).toBeVisible({ timeout: 10_000 });

  await page.locator(".settings-back").click();
  await expect(dashboard(page)).toBeVisible();
});

test("settings Test in Stable confirms then requests the dev build", async ({ page }) => {
  await mockFetch(page, {
    "/api/version": { version: "0.20.5", profile: "dev" },
  });
  await page.goto("/app.html#/settings");
  await page.evaluate(() => sessionStorage.removeItem("ajax-e2e-update-posted"));
  await expect(page.getByTestId("stable-installed")).toHaveText("0.20.5 (dev 0123456789ab)", {
    timeout: 10_000,
  });
  await expect(page.getByTestId("stable-available")).toHaveText("0.21.0");
  const testInStable = page.getByRole("button", { name: /Test in Stable/i });
  await expect(testInStable).toBeVisible();

  await testInStable.click();
  await expect(page.getByRole("button", { name: /Tap to confirm/i })).toBeVisible();
  await page.getByRole("button", { name: /Tap to confirm/i }).click();

  await expect
    .poll(() => page.evaluate(() => sessionStorage.getItem("ajax-e2e-update-posted")), {
      timeout: 15_000,
    })
    .toBe(JSON.stringify({ channel: "dev" }));
});

test("settings Update available installs the newer release", async ({ page }) => {
  await mockFetch(page, {
    "/api/version": { version: "0.20.5", profile: "dev" },
  });
  await page.goto("/app.html#/settings");
  await page.evaluate(() => sessionStorage.removeItem("ajax-e2e-update-posted"));
  const update = page.getByRole("button", { name: "Update to 0.21.0" });
  await expect(update).toBeVisible({ timeout: 10_000 });

  await update.click();
  await page.getByRole("button", { name: /Tap to confirm/i }).click();

  await expect
    .poll(() => page.evaluate(() => sessionStorage.getItem("ajax-e2e-update-posted")), {
      timeout: 15_000,
    })
    .toBe(JSON.stringify({ channel: "release" }));
});

test("settings Copy diagnostics report renders a per-check summary", async ({ page }) => {
  await installClipboardSpy(page);
  await mockFetch(page);
  await page.goto("/app.html#/settings");
  await expect(settings(page)).toBeVisible({ timeout: 10_000 });

  await page.locator(".settings-view").getByRole("button", { name: "Copy diagnostics report" }).click();
  await expect(page.getByTestId("diagnostics-checks")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByTestId("diagnostics-checks")).toContainText("health");
});

test("settings Copy Diagnostics surfaces a result and Dismiss clears it", async ({ page }) => {
  await installClipboardSpy(page);
  await mockFetch(page);
  await page.goto("/app.html#/settings");
  await expect(settings(page)).toBeVisible({ timeout: 10_000 });

  await page.locator(".settings-view").getByRole("button", { name: /Copy Diagnostics/i }).click();
  await expect(resultPanel(page)).toContainText("Diagnostics", { timeout: 10_000 });

  await resultPanel(page).getByRole("button", { name: "Dismiss" }).click();
  await expect(resultPanel(page)).toHaveCount(0);
});


test("new task sheet Cancel closes the sheet", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html");
  await expect(page.getByText("web/fix-login")).toBeVisible({ timeout: 10_000 });

  await page.locator(".bottom-nav [data-bottom-action='new-task']").click();
  await expect(page.locator("[data-testid='new-task-sheet']")).toBeVisible();

  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator("[data-testid='new-task-sheet']")).toHaveCount(0);
});

test("new task sheet Start submits and opens the task", async ({ page }) => {
  await mockFetch(page, {
    "/api/tasks": { ok: true, state_changed: true, cockpit: COCKPIT_FIXTURE, output: "started", error: null },
  });
  await page.goto("/app.html");
  await expect(page.getByText("web/fix-login")).toBeVisible({ timeout: 10_000 });

  await page.locator(".bottom-nav [data-bottom-action='new-task']").click();
  const sheet = page.locator("[data-testid='new-task-sheet']");
  await expect(sheet).toBeVisible();
  await sheet.locator("#new-task-title-input").fill("Add logout");
  await sheet.getByRole("button", { name: "Next" }).click();
  await expect(page.getByTestId("new-task-model-page")).toBeVisible();
  await sheet.getByRole("button", { name: "Start" }).click();

  await expect(page.locator("[data-testid='new-task-sheet']")).toHaveCount(0, { timeout: 10_000 });
  await expect(resultPanel(page)).toHaveCount(0);
  await expect(page.locator("[data-outlet='task']")).toHaveAttribute("data-handle", "web/add-logout", {
    timeout: 10_000,
  });
});

test("new task sheet steps to the harness model page", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html");
  await expect(page.getByText("web/fix-login")).toBeVisible({ timeout: 10_000 });

  await page.locator(".bottom-nav [data-bottom-action='new-task']").click();
  const sheet = page.locator("[data-testid='new-task-sheet']");
  await expect(sheet).toBeVisible();
  await sheet.locator("#new-task-title-input").fill("Add logout");
  await expect(page.getByTestId("new-task-model-page")).toHaveCount(0);

  await sheet.getByRole("radio", { name: "Cursor" }).click();
  await sheet.getByRole("button", { name: "Next" }).click();

  await expect(page.getByTestId("new-task-model-page")).toBeVisible();
  const preselected = sheet.getByRole("radio", { name: /Cursor Grok 4.6/ });
  await expect(preselected).toHaveAttribute("aria-checked", "true");
  expect(
    await sheet.locator(".sheet-card").evaluate((card) => card.scrollWidth - card.clientWidth),
  ).toBe(0);

  await sheet.getByRole("button", { name: "Back" }).click();
  await expect(sheet.locator("#new-task-title-input")).toHaveValue("Add logout");
});

test("long model catalog keeps Start reachable and scrolls to the default", async ({ page }) => {
  await mockFetch(page, { "/api/session/models": LONG_SESSION_MODELS });
  await page.goto("/app.html");
  await expect(page.getByText("web/fix-login")).toBeVisible({ timeout: 10_000 });

  await page.locator(".bottom-nav [data-bottom-action='new-task']").click();
  const sheet = page.locator("[data-testid='new-task-sheet']");
  await sheet.locator("#new-task-title-input").fill("Long catalog");
  await sheet.getByRole("button", { name: "Next" }).click();
  await expect(page.getByTestId("new-task-model-page")).toBeVisible();

  const modelPicker = sheet.locator(".model-picker");
  const defaultModel = sheet.getByRole("radio", { name: "Model 24" });

  await expect(defaultModel).toHaveAttribute("aria-checked", "true");
  expect(await modelPicker.getByRole("radio").count()).toBe(
    LONG_SESSION_MODELS.models.length,
  );
  await expect(sheet.getByRole("radio", { name: "Model 28" })).toHaveCount(1);

  const start = sheet.getByRole("button", { name: "Start" });
  const box = await start.boundingBox();
  const viewport = page.viewportSize();
  expect(box, "Start must be laid out").not.toBeNull();
  expect(box!.y + box!.height).toBeLessThanOrEqual(viewport!.height);

  expect(
    await modelPicker.evaluate((picker) => {
      const selected = picker.querySelector<HTMLElement>("[aria-checked='true']");
      if (!selected) return false;
      const rect = selected.getBoundingClientRect();
      const bounds = picker.getBoundingClientRect();
      return rect.top >= bounds.top && rect.bottom <= bounds.bottom;
    }),
  ).toBe(true);
});

test("agent picker is keyboard reachable and moves with arrow keys", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html");
  await expect(page.getByText("web/fix-login")).toBeVisible({ timeout: 10_000 });

  await page.locator(".bottom-nav [data-bottom-action='new-task']").click();
  const sheet = page.locator("[data-testid='new-task-sheet']");
  await expect(sheet).toBeVisible();

  await sheet.locator("#new-task-title-input").focus();
  await page.keyboard.press("Tab");
  await expect(sheet.getByRole("radio", { name: "Codex" })).toBeFocused();

  await page.keyboard.press("ArrowRight");
  await expect(sheet.getByRole("radio", { name: "Claude" })).toBeFocused();
  await expect(sheet.getByRole("radio", { name: "Claude" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
  await expect(sheet.getByRole("radio", { name: "Codex" })).toHaveAttribute(
    "aria-checked",
    "false",
  );
});


test("connection Copy Diagnostics jumps to the settings route", async ({ page }) => {
  await failCockpit(page);
  await page.goto("/app.html");
  await expect(page.locator(".connection-status")).toContainText("unreachable", { timeout: 10_000 });

  await page.locator(".connection-actions").getByRole("button", { name: /Copy Diagnostics/i }).click();
  await expect(settings(page)).toBeVisible();
});

test("connection Reload stays on the SPA when health is down #850", async ({ page }) => {
  await failCockpit(page);
  await page.goto("/app.html");
  await expect(page.locator(".connection-status")).toContainText("unreachable", { timeout: 10_000 });

  const reload = page.locator(".connection-actions").getByRole("button", { name: "Reload" });
  await expect(reload).toBeVisible();
  await expect(reload).toBeEnabled();
  const url = page.url();
  await reload.click();
  await expect(page.locator(".connection-status")).toContainText("unreachable");
  expect(page.url()).toBe(url);
});

test("connection Retry recovers when cockpit becomes reachable", async ({ page }) => {
  await mockFetch(page);
  await failCockpit(page);
  await page.goto("/app.html");
  const banner = page.locator(".connection-status");
  await expect(banner).toContainText("unreachable", { timeout: 10_000 });

  await page.evaluate((fixture) => {
    const orig = globalThis.fetch.bind(globalThis);
    globalThis.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
      const url =
        typeof input === "string" ? input
        : input instanceof URL ? input.href
        : (input as Request).url;
      if (url.includes("/api/cockpit")) {
        return new Response(JSON.stringify(fixture), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      return orig(input, init);
    };
  }, COCKPIT_FIXTURE);

  await banner.getByRole("button", { name: "Retry" }).click();
  await expect(banner).toHaveAttribute("data-state", "connected", { timeout: 10_000 });
  await expect(banner).not.toContainText("unreachable");
});

async function holdPress(page: Page, target: Locator) {
  const box = await target.boundingBox();
  if (!box) throw new Error("press target has no box");
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
}

test("1612 pressing an inline row action does not press the whole row", async ({ page }) => {
  await mockFetch(page);
  await page.goto("/app.html");
  const row = page.locator('.task-row[data-handle="web/fix-login"]');
  await expect(row).toBeVisible({ timeout: 10_000 });
  const rowBackground = () =>
    row.evaluate(async (el) => {
      await Promise.all(el.getAnimations().map((animation) => animation.finished));
      return getComputedStyle(el).backgroundColor;
    });
  const pressedBackground = await page.evaluate(() => {
    const probe = document.createElement("div");
    probe.style.background = "var(--paper-high)";
    document.body.append(probe);
    const color = getComputedStyle(probe).backgroundColor;
    probe.remove();
    return color;
  });

  await holdPress(page, row.locator(".task-row-title"));
  expect(await rowBackground()).toBe(pressedBackground);
  await page.mouse.move(1, 1);
  await page.mouse.up();

  await holdPress(page, row.locator(".task-row-actions .action", { hasText: "Review" }));
  expect(await rowBackground()).not.toBe(pressedBackground);
  await page.mouse.move(1, 1);
  await page.mouse.up();
});
