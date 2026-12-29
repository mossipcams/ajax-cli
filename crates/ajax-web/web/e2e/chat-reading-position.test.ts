import { expect, test, type Page } from "@playwright/test";
import {
  COCKPIT_FIXTURE,
  DETAIL_FIXTURE,
  emulateCoarsePointer,
  mockFetch,
  sessionEventJson,
  sessionSnapshotJson,
  type SessionServerEvent,
} from "./fixtures";

type TranscriptEntry = { cursor: number; event: SessionServerEvent };

async function openSessionChat(page: Page, extraEvents: SessionServerEvent[] = []) {
  await emulateCoarsePointer(page);
  await mockFetch(page, {
    "/api/cockpit": {
      ...COCKPIT_FIXTURE,
      cards: COCKPIT_FIXTURE.cards.map((card) =>
        card.qualified_handle === "web/fix-login" ? { ...card, session_capable: true } : card,
      ),
    },
    __detail__: {
      ...DETAIL_FIXTURE,
      session_capable: true,
      agent: "Cursor",
      status: "running",
      status_explanation: "Agent working",
    },
  });
  await page.addInitScript(() => {
    localStorage.setItem("ajax.web.session.orchestrationChat", "true");
  });

  const standard: TranscriptEntry[] = [];
  for (let i = 0; i < 30; i += 1) {
    standard.push({
      cursor: standard.length,
      event: { type: "message", role: "user", text: `Earlier question ${i}`, itemId: `u${i}` },
    });
    if (i === 0) {
      standard.push({
        cursor: standard.length,
        event: {
          type: "tool_call",
          callId: "call-0",
          title: "Read config",
          kind: "read",
          status: "completed",
          locations: [],
        },
      });
    }
    standard.push({
      cursor: standard.length,
      event: {
        type: "message",
        role: "agent",
        text: `Earlier answer ${i}. ${"Padding to overflow the transcript. ".repeat(4)}`,
        itemId: `a${i}`,
      },
    });
  }

  let nextCursor = standard.length + 1;
  let server: { send: (data: string) => void } | undefined;
  await page.routeWebSocket(/\/api\/tasks\/.*\/session/, (socket) => {
    server = socket;
    socket.onMessage((message) => {
      if (typeof message !== "string") return;
      const event = JSON.parse(message) as { clientMessageId?: string };
      void event;
    });
    const transcript: TranscriptEntry[] = [
      ...standard,
      ...extraEvents.map((event, index) => ({ cursor: standard.length + index, event })),
    ];
    nextCursor = transcript.length + 1;
    socket.send(
      sessionSnapshotJson({
        cursor: transcript.length,
        model: "auto",
        turnState: "idle",
        reset: true,
        transcript: transcript.map(({ cursor, event }) =>
          JSON.parse(sessionEventJson(cursor, event)) as Record<string, unknown>,
        ),
      }),
    );
  });
  await page.goto("/app.html#/session/web%2Ffix-login");
  await expect(page.getByTestId("session-chat")).toBeVisible();
  await expect(page.getByTestId("session-message-agent").last()).toContainText("Earlier answer 29");

  return {
    send: (event: SessionServerEvent) => {
      server?.send(sessionEventJson(nextCursor++, event));
    },
    extraEvents,
  };
}

async function dispatchTouchEvent(page: Page, type: string): Promise<void> {
  await page.getByTestId("session-thread").evaluate((node, eventType) => {
    const event = new Event(eventType, { bubbles: true });
    const touch = { clientX: 100, clientY: 300 };
    Object.defineProperty(event, "touches", {
      value: eventType === "touchend" ? [] : [touch],
    });
    Object.defineProperty(event, "changedTouches", {
      value: [touch],
    });
    node.dispatchEvent(event);
  }, type);
}

async function startReading(page: Page, offset = -1500) {
  const thread = page.getByTestId("session-thread");
  await dispatchTouchEvent(page, "touchstart");
  await thread.evaluate((node, scrollOffset) => {
    node.scrollTop = scrollOffset;
  }, offset);
  await expect(page.getByTestId("session-jump")).toBeVisible();
  await dispatchTouchEvent(page, "touchend");
  await page.waitForTimeout(150);
  const picked = await page.evaluate(() => {
    const thread = document.querySelector('[data-testid="session-thread"]');
    if (!thread) return null;
    const threadTop = thread.getBoundingClientRect().top;
    const messages = Array.from(
      document.querySelectorAll('[data-testid="session-message-agent"]'),
    );
    for (const message of messages) {
      if (message.getBoundingClientRect().top > threadTop + 40) {
        const match = /Earlier answer (\d+)\./.exec(message.textContent ?? "");
        if (match) return Number(match[1]);
      }
    }
    return null;
  });
  if (picked === null) throw new Error("no agent message below the thread top");
  const answerIndex = picked;
  return {
    text: `Earlier answer ${answerIndex}.`,
    top: async (): Promise<number | null> => {
      return page.evaluate((index) => {
        const messages = Array.from(
          document.querySelectorAll('[data-testid="session-message-agent"]'),
        );
        for (const message of messages) {
          const match = /Earlier answer (\d+)\./.exec(message.textContent ?? "");
          if (match && Number(match[1]) === index) {
            return Math.round(message.getBoundingClientRect().top);
          }
        }
        return null;
      }, answerIndex);
    },
  };
}

async function expectStays(
  read: () => Promise<number | null>,
  before: number,
  limit = 2,
): Promise<void> {
  await expect
    .poll(
      async () => {
        const now = await read();
        return now === null ? Number.POSITIVE_INFINITY : Math.abs(now - before);
      },
      { timeout: 5_000 },
    )
    .toBeLessThanOrEqual(limit);
}

// eslint-disable-next-line no-empty-pattern -- Playwright beforeEach fixture contract
test.beforeEach(({}, testInfo) => {
  test.skip(testInfo.project.name !== "mobile-webkit");
});

test("a long block being read keeps growing at its end", async ({ page }) => {
  await openSessionChat(page);
  await page.evaluate(() => {
    const messages = document.querySelectorAll('[data-testid="session-message-agent"]');
    const last = messages[messages.length - 1] as HTMLElement | undefined;
    if (!last) return;
    const pre = document.createElement("pre");
    pre.dataset.marker = "reading-position-long-block";
    pre.style.height = "2000px";
    last.appendChild(pre);
  });
  await page.waitForTimeout(200);
  const thread = page.getByTestId("session-thread");
  await dispatchTouchEvent(page, "touchstart");
  await thread.evaluate((node) => {
    node.scrollTop = -600;
  });
  await expect(page.getByTestId("session-jump")).toBeVisible();
  await dispatchTouchEvent(page, "touchend");
  await page.waitForTimeout(150);
  const preTop = async (): Promise<number> =>
    page.evaluate(() =>
      document.querySelector('[data-marker="reading-position-long-block"]')?.getBoundingClientRect().top ?? 0,
    );
  const before = await preTop();
  await page.evaluate(() => {
    const pre = document.querySelector('[data-marker="reading-position-long-block"]') as HTMLElement | null;
    if (pre) pre.style.height = "2300px";
  });
  await page.waitForTimeout(300);
  await expectStays(preTop, before);
  const beforeAgain = await preTop();
  await page.evaluate(() => {
    const pre = document.querySelector('[data-marker="reading-position-long-block"]') as HTMLElement | null;
    if (pre) pre.style.height = "2600px";
  });
  await page.waitForTimeout(300);
  await expectStays(preTop, beforeAgain);
});

test("new output below", async ({ page }) => {
  const { send } = await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  send({
    type: "message",
    role: "agent",
    text: `New output below. ${"Padding to make this message about five hundred characters long. ".repeat(9)}`,
    itemId: "below-1",
  });
  await page.waitForTimeout(300);
  await expectStays(reader.top, before!);
});

test("a block below grows and then collapses", async ({ page }) => {
  await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  await page.evaluate(() => {
    const messages = document.querySelectorAll('[data-testid="session-message-agent"]');
    const last = messages[messages.length - 1];
    const block = document.createElement("div");
    block.dataset.marker = "reading-position-block";
    block.style.height = "200px";
    last?.appendChild(block);
  });
  await page.waitForTimeout(300);
  await expectStays(reader.top, before!);
  await page.evaluate(() => {
    document.querySelector('[data-marker="reading-position-block"]')?.remove();
  });
  await page.waitForTimeout(300);
  await expectStays(reader.top, before!);
});

test("a block above grows and then collapses", async ({ page }) => {
  await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  await page.evaluate(() => {
    const first = document.querySelector('[data-testid="session-message-agent"]');
    const block = document.createElement("div");
    block.dataset.marker = "reading-position-block";
    block.style.height = "200px";
    first?.appendChild(block);
  });
  await page.waitForTimeout(300);
  await expectStays(reader.top, before!);
  await page.evaluate(() => {
    document.querySelector('[data-marker="reading-position-block"]')?.remove();
  });
  await page.waitForTimeout(300);
  await expectStays(reader.top, before!);
});

test("content below gets taller without a DOM change (a late image)", async ({ page }) => {
  await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  await page.evaluate(() => {
    const messages = document.querySelectorAll('[data-testid="session-message-agent"]');
    const last = messages[messages.length - 1] as HTMLElement | undefined;
    if (last) last.style.minHeight = "400px";
  });
  await page.waitForTimeout(300);
  await expectStays(reader.top, before!);
});

test("the screen gets narrower", async ({ page }) => {
  await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  const size = page.viewportSize();
  expect(size).not.toBeNull();
  await page.setViewportSize({ width: size!.width - 70, height: size!.height });
  await page.waitForTimeout(400);
  await expectStays(reader.top, before!);
});

test("expanding a step above the reader", async ({ page }) => {
  await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  await page.evaluate(() => {
    const button = document.querySelector('[data-testid="session-turn-work-summary"]');
    (button as HTMLElement | null)?.click();
  });
  await page.waitForTimeout(300);
  await expect(page.getByTestId("session-turn-work-summary")).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expectStays(reader.top, before!);
});

test("leaving for Diff while output arrives and coming back (#1708)", async ({ page }) => {
  const extraEvents: SessionServerEvent[] = [];
  await openSessionChat(page, extraEvents);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  const threadTop = await page.getByTestId("session-thread").evaluate((node) =>
    node.getBoundingClientRect().top,
  );
  const beforeOffset = before! - threadTop;
  await page.getByTestId("session-details").click();
  await page.getByRole("button", { name: "Show diff" }).click();
  await expect(page.getByTestId("diff-review")).toBeVisible();
  for (let i = 0; i < 3; i += 1) {
    extraEvents.push({
      type: "message",
      role: "agent",
      text: `Arrival ${i}. ${"Padding to make this arrival long enough to matter. ".repeat(9)}`,
      itemId: `arrival-${i}`,
    });
  }
  await page.getByTestId("diff-review").getByRole("button", { name: "← Back" }).click();
  for (let i = 0; i < 3; i += 1) {
    await expect(
      page.getByTestId("session-message-agent").filter({ hasText: `Arrival ${i}.` }),
    ).toHaveCount(1);
  }
  await expect
    .poll(async () => {
      const top = await reader.top();
      if (top === null) return Number.POSITIVE_INFINITY;
      const topNow = await page.getByTestId("session-thread").evaluate((node) =>
        node.getBoundingClientRect().top,
      );
      return Math.abs(top - topNow - beforeOffset);
    })
    .toBeLessThanOrEqual(4);
});

test("scrolling while output arrives moves the text exactly as far as the reader scrolled", async ({
  page,
}) => {
  await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  for (let round = 0; round < 12; round += 1) {
    await page.evaluate(async () => {
      const thread = document.querySelector('[data-testid="session-thread"]') as HTMLElement;
      thread.scrollTop -= 10;
      const messages = document.querySelectorAll('[data-testid="session-message-agent"]');
      const last = messages[messages.length - 1];
      const block = document.createElement("div");
      block.style.height = "40px";
      last?.appendChild(block);
      await new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
      });
    });
  }
  await expectStays(reader.top, before! + 120, 3);
});

test("at the latest message new output is followed", async ({ page }) => {
  const { send } = await openSessionChat(page);
  for (let i = 0; i < 3; i += 1) {
    send({
      type: "message",
      role: "agent",
      text: `Latest follow-up ${i}. ${"Padding to make this message long. ".repeat(9)}`,
      itemId: `latest-${i}`,
    });
  }
  send({ type: "turn_end", stopReason: "end_turn" });
  await expect(
    page.getByTestId("session-message-agent").filter({ hasText: "Latest follow-up 2." }),
  ).toHaveCount(1);
  expect(await page.getByTestId("session-thread").evaluate((node) => node.scrollTop)).toBeGreaterThanOrEqual(-2);
  await expect(page.getByTestId("session-jump")).toHaveCount(0);
});

test("jump to latest returns to following", async ({ page }) => {
  const { send } = await openSessionChat(page);
  const reader = await startReading(page);
  expect(await reader.top()).not.toBeNull();
  await expect(page.getByTestId("session-jump")).toBeVisible();
  await page.getByTestId("session-jump").click();
  send({
    type: "message",
    role: "agent",
    text: `Jumped latest. ${"Padding to make this message long. ".repeat(9)}`,
    itemId: "jumped-latest",
  });
  send({ type: "turn_end", stopReason: "end_turn" });
  await expect(
    page.getByTestId("session-message-agent").filter({ hasText: "Jumped latest." }),
  ).toHaveCount(1);
  expect(await page.getByTestId("session-thread").evaluate((node) => node.scrollTop)).toBeGreaterThanOrEqual(-2);
  await expect(page.getByTestId("session-jump")).toHaveCount(0);
});

test("sub-pixel noise does not add up", async ({ page }) => {
  await openSessionChat(page);
  const reader = await startReading(page);
  const before = await reader.top();
  expect(before).not.toBeNull();
  for (let round = 0; round < 40; round += 1) {
    const paddingBottom = round % 2 === 0 ? "0.4px" : "0px";
    await page.evaluate(async (value: string) => {
      const messages = document.querySelectorAll('[data-testid="session-message-agent"]');
      const last = messages[messages.length - 1] as HTMLElement | undefined;
      if (last) last.style.paddingBottom = value;
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    }, paddingBottom);
  }
  await page.waitForTimeout(300);
  await expectStays(reader.top, before!, 1);
});

test("starting to scroll up while output streams is not pulled back", async ({ page }) => {
  await openSessionChat(page);
  await page.evaluate(async () => {
    const thread = document.querySelector('[data-testid="session-thread"]') as HTMLElement;
    const dispatchTouch = (type: string) => {
      const event = new Event(type, { bubbles: true });
      const touch = { clientX: 100, clientY: 300 };
      Object.defineProperty(event, "touches", {
        value: type === "touchend" ? [] : [touch],
      });
      Object.defineProperty(event, "changedTouches", {
        value: [touch],
      });
      thread.dispatchEvent(event);
    };
    dispatchTouch("touchstart");
    for (let round = 0; round < 10; round += 1) {
      thread.scrollTop -= 30;
      const messages = document.querySelectorAll('[data-testid="session-message-agent"]');
      const last = messages[messages.length - 1] as HTMLElement | undefined;
      const block = document.createElement("div");
      block.style.height = "40px";
      last?.appendChild(block);
      await new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
      });
    }
    dispatchTouch("touchend");
  });
  expect(await page.getByTestId("session-thread").evaluate((node) => node.scrollTop)).toBeLessThanOrEqual(-300);
  await expect(page.getByTestId("session-jump")).toBeVisible();
});
