import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { screen } from "@testing-library/react";
import taskDetail from "@/fixtures/task-detail.json";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import {
  chatH,
  chatSurfaceSource,
  mountChat,
  openSwitchPanel,
  openTaskDetails,
  prepareChatSurface,
  emitConnectedSnapshot,
  stylesSource,
} from "./ChatSurface.testHarness";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  sessionStorage.clear();
});

const detail = taskDetail as BrowserTaskDetail;
const labelCss = (sheet: string) => stylesSource.match(new RegExp(`\\${sheet} \\.field-label\\s*\\{([^}]*)\\}`))?.[1] ?? "";

describe("ChatSurface task details polish", () => {
  beforeEach(prepareChatSurface);

  it.each([".session-details-sheet", ".session-model-switch-sheet"])("%s field labels use tracked uppercase chrome", (sheet) => {
    const css = labelCss(sheet);
    expect(css).toMatch(/text-transform:\s*uppercase/);
    expect(css).toMatch(/letter-spacing:\s*var\(--tracking-label\)/);
    expect(css).toMatch(/color:\s*var\(--ink-muted\)/);
  });

  it("lifts Close to 44px in the task details sheet", () => {
    const css = stylesSource.match(/\.session-details-sheet \.session-sheet-header \.pill[\s\S]*?\{([^}]*)\}/)?.[1] ?? "";
    expect(css).toMatch(/min-height:\s*44px/);
  });

  it("does not give the first sheet ActionBar action primary fill", () => {
    const css = stylesSource.match(/\.session-sheet-actions-muted \.action\.primary\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(css).toMatch(/background:\s*transparent/);
    expect(css).not.toMatch(/background:\s*var\(--accent\)/);
  });

  it("exposes aria-expanded on Details and Switch", async () => {
    chatH.autoReady = false;
    mountChat({ detail: { ...detail, agent: "cursor" } });
    emitConnectedSnapshot("composer-2.5", [
      { id: "model", category: "model", name: "Model", type: "select", currentValue: "composer-2.5", choices: [{ value: "composer-2.5", name: "Composer 2.5" }, { value: "auto", name: "Auto" }] },
    ]);
    const details = screen.getByTestId("session-details");
    expect(details).toHaveAttribute("aria-expanded", "false");
    expect(details).toHaveAttribute("aria-controls");
    openTaskDetails();
    expect(details).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByTestId("harness-swap")).not.toHaveClass("is-open");
    openSwitchPanel();
    expect(screen.getByTestId("harness-swap")).toHaveClass("is-open");
    expect(await screen.findByTestId("harness-swap-harness-only")).toBeInTheDocument();
  });

  it.each([
    {
      name: "pins observation error under identity with the task-detail prefix",
      detail: { ...detail, runtime_observation_error: "tmux session missing" },
      setup: openTaskDetails,
      assert: () => {
        const identity = screen.getByTestId("session-task-identity");
        const observationError = screen.getByTestId("session-observation-error");
        expect(observationError).toHaveTextContent("Observation error: tmux session missing");
        expect(identity.compareDocumentPosition(observationError) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        expect(observationError.compareDocumentPosition(screen.getByTestId("harness-swap")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      },
    },
    {
      name: "does not render a separate in-session model picker (#979)",
      detail: { ...detail, agent: "cursor" },
      setup: openTaskDetails,
      assert: () => {
        expect(screen.queryByTestId("session-model-select")).not.toBeInTheDocument();
        expect(screen.getByTestId("harness-swap")).toBeInTheDocument();
      },
    },
  ])("$name", ({ detail: task, setup, assert }) => {
    mountChat({ detail: task });
    setup();
    assert();
  });
});

describe("ChatSurface ownership", () => {
  it("keeps ChatSurface imports on public module boundaries", () => {
    for (const pattern of [/@\/features\/task\/ActionBar/, /@\/features\/task\/HarnessSwap/, /@\/features\/task\/TaskMetaDetails/, /@\/features\/task\/TaskLoadError/, /visibleTaskActions/]) {
      expect(chatSurfaceSource).not.toMatch(pattern);
    }
    for (const pattern of [/\.\/composer\/public/, /\.\/conversation\/public/, /\.\/scrolling\/public/, /\.\/session\/public/, /\.\/status\/ChatLiveHead/, /\.\/model\/ChatModelPresentation/, /\.\/model\/notice/]) {
      expect(chatSurfaceSource).toMatch(pattern);
    }
    for (const pattern of [/\.\/session\/reducer/, /\.\/session\/transport\/contracts/, /buildHeadView/, /@\/features\/terminal\/useTaskTerminalSpeech/, /@xterm\/xterm/, /terminalConnection/, /useSessionChatViewport/, /\.\/speech\/useChatSpeech/]) {
      expect(chatSurfaceSource).not.toMatch(pattern);
    }
  });
});