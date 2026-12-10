import { describe, it, expect, afterEach } from "vitest";
import { sessionHash, taskHash } from "@/shared/lib/routes";
import type { BrowserCockpitView, BrowserTaskDetail } from "@/shared/lib/types";
import {
  clearTaskTerminalPreferred,
  writeTaskTerminalPreferred,
} from "./taskViewPreference";
import {
  cockpitSessionCapable,
  detailSessionCapable,
  openTaskWorkspaceHash,
  resolveTaskWorkspaceHash,
  shouldRedirectSessionToTerminal,
} from "./taskWorkspaceRouting";

const HANDLE = "web/fix-login";

function cockpit(
  cards: Array<{ qualified_handle: string; session_capable?: boolean }>,
): BrowserCockpitView {
  return {
    backend: { version: "test" },
    repos: { repos: [] },
    cards: cards.map((card, index) => ({
      id: `card-${index}`,
      repo: "web",
      title: "Task",
      status: "waiting",
      last_activity_unix_secs: 0,
      actions: [],
      ...card,
    })),
    inbox: { items: [] },
  } as BrowserCockpitView;
}

function detail(overrides: Partial<BrowserTaskDetail> = {}): BrowserTaskDetail {
  return {
    qualified_handle: HANDLE,
    repo: "web",
    title: "Fix login",
    branch: "ajax/fix-login",
    base_branch: "main",
    worktree_path: "/repo/web__worktrees/ajax-fix-login",
    tmux_session: "ajax-web-fix-login",
    lifecycle: "Reviewable",
    agent: "Codex",
    agent_status: "Idle",
    status: "waiting",
    status_explanation: "Ready for review",
    actions: [],
    live_status_kind: "WaitingForApproval",
    live_status_summary: "waiting",
    annotations: [],
    created_unix_secs: 0,
    last_activity_unix_secs: 0,
    agent_attempts: [],
    ...overrides,
  };
}

afterEach(() => {
  clearTaskTerminalPreferred(HANDLE);
  localStorage.clear();
});

describe("cockpitSessionCapable", () => {
  it.each([
    ["session-capable match", [{ qualified_handle: HANDLE, session_capable: true }], true],
    ["non session-capable card", [{ qualified_handle: HANDLE, session_capable: false }], false],
    ["no matching handle", [{ qualified_handle: "web/other", session_capable: true }], false],
  ] as const)("%s", (_label, cards, expected) => {
    expect(cockpitSessionCapable(HANDLE, cockpit([...cards]))).toBe(expected);
  });

  it("returns false when cockpit is missing", () => {
    expect(cockpitSessionCapable(HANDLE, null)).toBe(false);
    expect(cockpitSessionCapable(HANDLE, undefined)).toBe(false);
  });
});

describe("detailSessionCapable", () => {
  const view = cockpit([{ qualified_handle: HANDLE, session_capable: true }]);

  it.each([
    ["detail matches capable cockpit", detail(), view, true],
    ["null detail", null, view, false],
    ["undefined detail", undefined, view, false],
    [
      "handle mismatch",
      detail({ qualified_handle: "web/other" }),
      view,
      false,
    ],
    ["explicit session_capable false", detail({ session_capable: false }), view, false],
    [
      "cockpit not session-capable",
      detail(),
      cockpit([{ qualified_handle: HANDLE, session_capable: false }]),
      false,
    ],
  ] as const)("%s", (_label, taskDetail, cockpitView, expected) => {
    expect(detailSessionCapable(taskDetail, HANDLE, cockpitView)).toBe(expected);
  });
});

describe("resolveTaskWorkspaceHash", () => {
  it.each([
    [
      "Chat when orchestration on and Terminal not preferred",
      { orchestrationChat: true, sessionCapable: true, terminalPreferred: false },
      () => sessionHash(HANDLE),
    ],
    [
      "Terminal when preferred",
      { orchestrationChat: true, sessionCapable: true, terminalPreferred: true },
      () => taskHash(HANDLE),
    ],
    [
      "Terminal when not session-capable",
      { orchestrationChat: true, sessionCapable: false, terminalPreferred: false },
      () => taskHash(HANDLE),
    ],
    [
      "Terminal when orchestration Chat off",
      { orchestrationChat: false, sessionCapable: true, terminalPreferred: false },
      () => taskHash(HANDLE),
    ],
  ] as const)("%s", (_label, options, expectedHash) => {
    expect(resolveTaskWorkspaceHash(HANDLE, options)).toBe(expectedHash());
  });

  it("reads terminal preference from storage when terminalPreferred is omitted", () => {
    writeTaskTerminalPreferred(HANDLE);
    expect(
      resolveTaskWorkspaceHash(HANDLE, {
        orchestrationChat: true,
        sessionCapable: true,
      }),
    ).toBe(taskHash(HANDLE));
  });
});

describe("shouldRedirectSessionToTerminal", () => {
  it.each([
    ["null detail", null, false],
    ["handle mismatch", detail({ qualified_handle: "web/other" }), false],
    [
      "session_capable false for non-acp agent",
      detail({ session_capable: false, agent: "Other" }),
      true,
    ],
    ["session-capable without Terminal preference", detail(), false],
  ] as const)("%s", (_label, taskDetail, expected) => {
    expect(shouldRedirectSessionToTerminal(HANDLE, taskDetail)).toBe(expected);
  });

  it("does not redirect acp-capable tasks solely because session_capable is false (#1092)", () => {
    expect(
      shouldRedirectSessionToTerminal(
        HANDLE,
        detail({ session_capable: false, agent: "Codex" }),
      ),
    ).toBe(false);
  });

  it("returns true when Terminal is preferred", () => {
    writeTaskTerminalPreferred(HANDLE);
    expect(shouldRedirectSessionToTerminal(HANDLE, detail())).toBe(true);
  });
});

describe("openTaskWorkspaceHash", () => {
  it.each([
    [
      "Chat-default routing",
      { orchestrationChat: true, sessionCapable: true },
      () => sessionHash(HANDLE),
    ],
    [
      "non-capable fallback",
      { orchestrationChat: true, sessionCapable: false },
      () => taskHash(HANDLE),
    ],
    [
      "orchestration Chat off",
      { orchestrationChat: false, sessionCapable: true },
      () => taskHash(HANDLE),
    ],
  ] as const)("matches resolveTaskWorkspaceHash for %s", (_label, options, expectedHash) => {
    expect(openTaskWorkspaceHash(HANDLE, options)).toBe(
      resolveTaskWorkspaceHash(HANDLE, options),
    );
    expect(openTaskWorkspaceHash(HANDLE, options)).toBe(expectedHash());
  });
});