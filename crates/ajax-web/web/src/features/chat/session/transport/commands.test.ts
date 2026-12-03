import { afterEach, describe, expect, it } from "vitest";

import { browserChatHandle, browserChatModelKey, sessionSocketUrl } from "./commands";

function socketBase(): string {
  const protocol = location.protocol === "https:" ? "wss:" : "ws:";
  return `${protocol}//${location.host}`;
}

describe("sessionSocketUrl", () => {
  afterEach(() => {
    localStorage.clear();
  });

  it("keeps task handles on the tasks session socket", () => {
    expect(sessionSocketUrl("web/fix-login")).toBe(
      `${socketBase()}/api/tasks/web%2Ffix-login/session`,
    );
    expect(sessionSocketUrl("web/fix-login", "composer-2.5", 4, true)).toBe(
      `${socketBase()}/api/tasks/web%2Ffix-login/session?model=composer-2.5&cursor=4&snapshotTail=1`,
    );
  });

  it("routes @browser handles to the browser chat socket", () => {
    expect(sessionSocketUrl(browserChatHandle("claude"))).toBe(
      `${socketBase()}/api/browser/chat/claude`,
    );
  });

  it("uses the stored model when no explicit model is given", () => {
    localStorage.setItem(browserChatModelKey("pi"), "kimi-k2.5");
    expect(sessionSocketUrl(browserChatHandle("pi"))).toBe(
      `${socketBase()}/api/browser/chat/pi?model=kimi-k2.5`,
    );
  });

  it("prefers an explicit model over the stored one", () => {
    localStorage.setItem(browserChatModelKey("claude"), "opus-4.1");
    expect(sessionSocketUrl(browserChatHandle("claude"), "sonnet-4.6")).toBe(
      `${socketBase()}/api/browser/chat/claude?model=sonnet-4.6`,
    );
  });

  it("appends cursor and snapshotTail params for browser chat handles", () => {
    expect(sessionSocketUrl(browserChatHandle("cursor"), undefined, 7, true)).toBe(
      `${socketBase()}/api/browser/chat/cursor?cursor=7&snapshotTail=1`,
    );
  });

  it("omits the model param when nothing is stored", () => {
    expect(sessionSocketUrl(browserChatHandle("codex"))).toBe(
      `${socketBase()}/api/browser/chat/codex`,
    );
  });
});
