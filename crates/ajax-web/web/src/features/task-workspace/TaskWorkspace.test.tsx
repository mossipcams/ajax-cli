import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, render, screen, waitFor, fireEvent, within } from "@testing-library/react";
import type { ComponentProps, ReactNode } from "react";
import TaskWorkspace from "./TaskWorkspace";
import taskDetail from "@/fixtures/task-detail.json";
import { writeOrchestrationChatEnabled } from "@/features/settings/public";
import { sessionHash, taskHash } from "@/shared/lib/routes";
import type { RemoteResource } from "@/shared/lib/types";
import type { BrowserTaskDetail, WebAction } from "@/shared/lib/types";
import * as api from "@/shared/lib/api";
import {
  readComposerDraft,
  readComposerQueue,
  writeComposerDraft,
  writeComposerQueue,
} from "@/features/chat/composer/public";
import { commitConfirmedAction } from "@/features/task/taskMutations";
import { DROP_UNDO_MS } from "@/shared/lib/polling";

const chatSurfaceCapture = vi.hoisted(() => ({
  latest: null as null | {
    onSessionActivity?: (activity: {
      model: string;
      busy: boolean;
      restartAgent?: () => boolean;
    }) => void;
  },
  stubSurface: false,
}));

vi.mock("@/features/chat/public", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/features/chat/public")>();
  const CapturingChatSurface = (props: ComponentProps<typeof actual.ChatSurface>) => {
    chatSurfaceCapture.latest = props;
    if (chatSurfaceCapture.stubSurface) {
      return <section data-testid="session-chat">{props.workspaceHeader}</section>;
    }
    return <actual.ChatSurface {...props} />;
  };
  return { ...actual, ChatSurface: CapturingChatSurface };
});

function readyDetail(data: BrowserTaskDetail): RemoteResource<BrowserTaskDetail> {
  return { status: "ready", data, error: null };
}

function headAction(action: string, label: string, destructive = false) {
  return { action, label, destructive } as unknown as BrowserTaskDetail["actions"][number];
}

function capturedHeadActions(): ReactNode {
  return (chatSurfaceCapture.latest as unknown as { headActions?: ReactNode } | null)?.headActions;
}

function stubSessionModelsFetch() {
  vi.stubGlobal(
    "fetch",
    vi.fn((input: RequestInfo | URL) => {
      const path = String(input);
      if (path.startsWith("/api/session/models")) {
        return Promise.resolve({
          ok: true,
          status: 200,
          text: () =>
            Promise.resolve(JSON.stringify({ models: [{ id: "auto", label: "Auto" }] })),
        });
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }),
  );
}

function renderWorkspace(overrides: Partial<ComponentProps<typeof TaskWorkspace>> = {}) {
  return render(<TaskWorkspace {...workspaceProps(overrides)} />);
}

function workspaceProps(
  overrides: Partial<ComponentProps<typeof TaskWorkspace>> = {},
): ComponentProps<typeof TaskWorkspace> {
  return {
    handle: "web/fix-login",
    mode: "chat",
    detail: readyDetail({ ...taskDetail, session_capable: true }),
    orchestrationChat: true,
    onGo: vi.fn(),
    onBack: vi.fn(),
    onOpenDiff: vi.fn(),
    ...overrides,
  };
}

function confirmFromShell(
  onResult: ReturnType<typeof vi.fn>,
  callbacks: Parameters<typeof commitConfirmedAction>[3],
  dropHandles: Parameters<typeof commitConfirmedAction>[4],
) {
  const options = onResult.mock.calls.at(-1)?.[3] as {
    pendingConfirm: { action: WebAction; handle: string; interactionId: string };
  };
  commitConfirmedAction(
    options.pendingConfirm.action,
    options.pendingConfirm.handle,
    options.pendingConfirm.interactionId,
    callbacks,
    dropHandles,
  );
}

describe("TaskWorkspace", () => {
  beforeEach(() => {
    localStorage.clear();
    chatSurfaceCapture.stubSurface = false;
    writeOrchestrationChatEnabled(true);
    vi.stubGlobal(
      "WebSocket",
      class {
        readyState = 1;
        close() {}
        addEventListener() {}
        send() {}
      },
    );
    vi.stubGlobal(
      "ResizeObserver",
      class MockResizeObserver {
        observe = vi.fn();
        disconnect = vi.fn();
      },
    );
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    localStorage.clear();
  });

  it("keeps acp-capable chat tasks on chat when not yet provisioned (#1092)", async () => {
    stubSessionModelsFetch();
    const onGo = vi.fn();
    renderWorkspace({
      detail: readyDetail({ ...taskDetail, session_capable: false, agent: "Codex" }),
      onGo,
    });
    expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
    expect(onGo).not.toHaveBeenCalled();
  });

  it("redirects non-acp chat tasks to terminal when session_capable is false", async () => {
    const onGo = vi.fn();
    renderWorkspace({
      detail: readyDetail({ ...taskDetail, session_capable: false, agent: "Other" }),
      onGo,
    });
    await waitFor(() => expect(onGo).toHaveBeenCalledWith(taskHash("web/fix-login")));
  });

  it("renders terminal mode with task detail", () => {
    renderWorkspace({ mode: "terminal", detail: readyDetail(taskDetail) });
    expect(screen.getByTestId("task-detail")).toBeInTheDocument();
  });

  it("renders chat mode for session-capable tasks", async () => {
    stubSessionModelsFetch();
    renderWorkspace();
    expect(await screen.findByTestId("session-chat")).toBeInTheDocument();
    const header = screen.getByTestId("mobile-chrome-header");
    expect(within(header).queryByText("Waiting", { exact: true })).not.toBeInTheDocument();
    expect(window.location.hash).not.toBe(sessionHash("web/fix-login"));
  });

  it("refreshes task detail only when the session stream busy state changes", async () => {
    chatSurfaceCapture.stubSurface = true;
    stubSessionModelsFetch();
    const onMutated = vi.fn();
    renderWorkspace({ onMutated });
    await screen.findByTestId("session-chat");
    const emit = (busy: boolean) =>
      act(() => {
        chatSurfaceCapture.latest?.onSessionActivity?.({ model: "auto", busy });
      });

    emit(false);
    const baseline = onMutated.mock.calls.length;
    emit(true);
    expect(onMutated).toHaveBeenCalledTimes(baseline + 1);
    emit(true);
    expect(onMutated).toHaveBeenCalledTimes(baseline + 1);
    emit(false);
    expect(onMutated).toHaveBeenCalledTimes(baseline + 2);
  });

  it("sends the session restart when Restart agent is confirmed in details", async () => {
    chatSurfaceCapture.stubSurface = true;
    stubSessionModelsFetch();
    renderWorkspace();
    await screen.findByTestId("session-chat");
    const restartAgent = vi.fn(() => true);
    act(() => {
      chatSurfaceCapture.latest?.onSessionActivity?.({
        model: "auto",
        busy: false,
        restartAgent,
      });
    });
    fireEvent.click(screen.getByTestId("session-details"));
    fireEvent.click(screen.getByTestId("session-restart-agent"));
    expect(restartAgent).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("session-restart-agent"));
    expect(restartAgent).toHaveBeenCalledOnce();
  });

  it("opens one task details sheet from chat header Details", async () => {
    stubSessionModelsFetch();
    renderWorkspace();
    await screen.findByTestId("session-chat");
    expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("session-details"));
    expect(screen.getByTestId("task-details-sheet")).toBeInTheDocument();
  });

  it.each([
    ["task-details", "terminal header Details"],
    ["task-meta-details-trigger", "terminal footer Task details"],
  ])("opens one task details sheet from %s", (triggerId) => {
    renderWorkspace({
      mode: "terminal",
      detail: readyDetail({ ...taskDetail, session_capable: true }),
    });
    expect(screen.getByTestId("task-detail")).toBeInTheDocument();
    expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId(triggerId));
    expect(screen.getByTestId("task-details-sheet")).toBeInTheDocument();
  });

  it("closes task details when a non-drop confirm opens behind the sheet", () => {
    const props = workspaceProps({
      mode: "terminal",
      detail: readyDetail({ ...taskDetail, session_capable: true }),
    });
    const { rerender } = render(<TaskWorkspace {...props} />);
    fireEvent.click(screen.getByTestId("task-details"));
    expect(screen.getByTestId("task-details-sheet")).toBeInTheDocument();
    rerender(<TaskWorkspace {...props} pendingConfirmAction="merge-pr" />);
    expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument();
  });

  describe("session busy convergence", () => {
    beforeEach(() => {
      chatSurfaceCapture.stubSurface = true;
      vi.useFakeTimers();
    });

    afterEach(() => {
      vi.useRealTimers();
      chatSurfaceCapture.stubSurface = false;
    });

    const emit = (busy: boolean) =>
      act(() => {
        chatSurfaceCapture.latest?.onSessionActivity?.({ model: "auto", busy });
      });

    function chatTree(status: BrowserTaskDetail["status"], onMutated: () => void) {
      return (
        <TaskWorkspace
          {...workspaceProps({
            detail: readyDetail({ ...taskDetail, session_capable: true, status }),
            onMutated,
          })}
        />
      );
    }

    it("refetches every second while busy until the server status reports running", () => {
      const onMutated = vi.fn();
      const view = render(chatTree("idle", onMutated));
      emit(false);
      emit(true);
      const afterFlip = onMutated.mock.calls.length;
      act(() => vi.advanceTimersByTime(1000));
      expect(onMutated).toHaveBeenCalledTimes(afterFlip + 1);
      act(() => vi.advanceTimersByTime(1000));
      expect(onMutated).toHaveBeenCalledTimes(afterFlip + 2);

      view.rerender(chatTree("running", onMutated));
      const afterRunning = onMutated.mock.calls.length;
      act(() => vi.advanceTimersByTime(3000));
      expect(onMutated).toHaveBeenCalledTimes(afterRunning);
    });

    it("keeps refetching a waiting status while the stream is busy, then stops once running", () => {
      const onMutated = vi.fn();
      const view = render(chatTree("waiting", onMutated));
      emit(false);
      emit(true);
      const afterFlip = onMutated.mock.calls.length;
      act(() => vi.advanceTimersByTime(1000));
      expect(onMutated).toHaveBeenCalledTimes(afterFlip + 1);
      act(() => vi.advanceTimersByTime(1000));
      expect(onMutated).toHaveBeenCalledTimes(afterFlip + 2);

      view.rerender(chatTree("running", onMutated));
      const afterRunning = onMutated.mock.calls.length;
      act(() => vi.advanceTimersByTime(3000));
      expect(onMutated).toHaveBeenCalledTimes(afterRunning);
    });

    it("does not interval-refetch when the stream is not busy", () => {
      const onMutated = vi.fn();
      render(chatTree("idle", onMutated));
      emit(false);
      emit(true);
      emit(false);
      const afterFlip = onMutated.mock.calls.length;
      act(() => vi.advanceTimersByTime(3000));
      expect(onMutated).toHaveBeenCalledTimes(afterFlip);
    });
  });

  describe("Drop dismiss composer cleanup", () => {
    beforeEach(() => {
      vi.useFakeTimers();
    });

    afterEach(() => {
      vi.useRealTimers();
      vi.restoreAllMocks();
    });

    function renderTerminalDrop(onResult: ReturnType<typeof vi.fn>, onDismiss?: () => void) {
      writeComposerDraft("web/fix-login", onDismiss ? "leftover draft" : "keep on undo");
      writeComposerQueue("web/fix-login", {
        status: "queued",
        text: onDismiss ? "leftover queue" : "keep queue",
      });
      renderWorkspace({
        mode: "terminal",
        detail: readyDetail(taskDetail),
        onResult,
        onDismiss,
      });
    }

    it("clears stored composer draft and queued follow-up when Drop dismisses", async () => {
      vi.spyOn(api, "postOperation").mockResolvedValue({ ok: true, response: {} });
      const onResult = vi.fn();
      const onDismiss = vi.fn();
      const dropHandles = {
        dropTimerRef: { current: null as ReturnType<typeof setTimeout> | null },
        dropResolvedRef: { current: false },
      };
      renderTerminalDrop(onResult, onDismiss);
      fireEvent.click(screen.getByText("Drop"));
      confirmFromShell(onResult, { onResult, onDismiss }, dropHandles);
      vi.advanceTimersByTime(DROP_UNDO_MS);
      await vi.runAllTimersAsync();
      expect(onDismiss).toHaveBeenCalledOnce();
      expect(readComposerDraft("web/fix-login")).toBe("");
      expect(readComposerQueue("web/fix-login")).toEqual({ status: "idle" });
    });

    it("does not clear composer presentation state when Drop is undone", async () => {
      vi.spyOn(api, "postOperation").mockResolvedValue({ ok: true, response: {} });
      const onResult = vi.fn();
      const dropHandles = {
        dropTimerRef: { current: null as ReturnType<typeof setTimeout> | null },
        dropResolvedRef: { current: false },
      };
      renderTerminalDrop(onResult);
      fireEvent.click(screen.getByText("Drop"));
      confirmFromShell(onResult, { onResult }, dropHandles);
      const undoCall = onResult.mock.calls.find(
        (call) => call[0] === "Dropping web/fix-login…",
      )?.[3] as { onUndo: () => void };
      undoCall.onUndo();
      expect(readComposerDraft("web/fix-login")).toBe("keep on undo");
      expect(readComposerQueue("web/fix-login")).toEqual({
        status: "queued",
        text: "keep queue",
      });
    });
  });

  describe("chat head actions (#1888)", () => {
    beforeEach(() => {
      chatSurfaceCapture.stubSurface = true;
      stubSessionModelsFetch();
    });

    function renderWithActions(status: BrowserTaskDetail["status"], actions: ReturnType<typeof headAction>[]) {
      renderWorkspace({
        detail: readyDetail({ ...taskDetail, session_capable: true, status, actions }),
      });
      return screen.getByTestId("session-chat");
    }

    function renderCapturedHeadActions() {
      const headActions = capturedHeadActions();
      return render(<>{headActions}</>);
    }

    it("shows Create PR but not Resume or Drop when idle", async () => {
      renderWithActions("idle", [
        headAction("create-pr", "Create PR"),
        headAction("resume", "Resume"),
        headAction("drop", "Drop", true),
      ]);
      await screen.findByTestId("session-chat");
      renderCapturedHeadActions();
      expect(screen.getByRole("button", { name: "Create PR" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Resume" })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Drop" })).not.toBeInTheDocument();
    });

    it("passes no head actions when idle and only resume and drop remain", async () => {
      renderWithActions("idle", [headAction("resume", "Resume"), headAction("drop", "Drop", true)]);
      await screen.findByTestId("session-chat");
      expect(capturedHeadActions()).toBeNull();
    });

    it("shows Create PR but not Resume when waiting", async () => {
      renderWithActions("waiting", [headAction("create-pr", "Create PR"), headAction("resume", "Resume")]);
      await screen.findByTestId("session-chat");
      renderCapturedHeadActions();
      expect(screen.getByRole("button", { name: "Create PR" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Resume" })).not.toBeInTheDocument();
    });
  });
});