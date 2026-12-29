import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { fireEvent, screen, act } from "@testing-library/react";
import { PAGE_SETTLE_MS } from "@/shared/navigation/pageStack";
import * as webSessionTransport from "./session/transport/public";
import { ChatWithSheet, chatH, flushRaf, mountChat, prepareChatSurface, send, transport } from "./ChatSurface.testHarness";
import { installTranscriptScrollIntoViewMock, scrollThreadToHistory, stubScrollMetrics } from "./scrolling/transcriptLayout.testHelpers";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  sessionStorage.clear();
});

async function swipeRightOnTranscript(onBack: ReturnType<typeof vi.fn>, select: "none" | "before" | "after") {
  send({ type: "message", role: "agent", text: "Selectable answer", itemId: "a1" });
  window.location.hash = "#/session/web%2Ffix-login";
  send({ type: "turn_end", stopReason: "end_turn" });
  Object.defineProperty(screen.getByTestId("session-chat"), "clientWidth", { value: 390, configurable: true });
  const message = screen.getByTestId("session-message-agent");
  const selectContents = () => {
    const range = document.createRange();
    range.selectNodeContents(message);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);
  };
  if (select === "before") selectContents();
  fireEvent.touchStart(message, { changedTouches: [{ clientX: 120, clientY: 40 }] });
  if (select === "after") selectContents();
  fireEvent.touchMove(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
  fireEvent.touchEnd(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
  await act(async () => { await vi.advanceTimersByTimeAsync(PAGE_SETTLE_MS + 50); });
  window.getSelection()?.removeAllRanges();
  return onBack;
}

describe("ChatSurface smoke", () => {
  beforeEach(prepareChatSurface);

  it.each([
    {
      name: "keeps replayed chat history when the session becomes ready",
      run: () => {
        chatH.autoReady = false;
        mountChat();
        send({ type: "message", role: "user", text: "Prior question", itemId: "u1" });
        send({ type: "message", role: "agent", text: "Prior answer", itemId: "a1" });
        send({ type: "turn_end", stopReason: "end_turn" });
        act(() => chatH.ready?.("auto"));
        expect(screen.getByTestId("session-message-user")).toHaveTextContent("Prior question");
        expect(screen.getByTestId("session-message-agent")).toHaveTextContent("Prior answer");
      },
    },
    {
      name: "composes the live head, transcript, and composer",
      run: () => {
        mountChat();
        expect(screen.getByTestId("session-chat")).toBeInTheDocument();
        expect(screen.getByTestId("session-head")).toBeInTheDocument();
        expect(screen.getByTestId("session-composer")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "Send" })).toBeInTheDocument();
      },
    },
    {
      name: "docks the composer below the transcript scroller, not inside it",
      run: () => {
        mountChat();
        const chat = screen.getByTestId("session-chat");
        const surface = screen.getByTestId("session-chat-surface");
        const thread = screen.getByTestId("session-thread");
        const composer = screen.getByTestId("session-composer");
        expect(thread).not.toContainElement(composer);
        expect(chat).toContainElement(composer);
        expect(surface).toContainElement(thread);
        expect(surface).toContainElement(composer);
      },
    },
  ])("$name", ({ run }) => run());

  it("offers explicit recovery after restore failure", () => {
    mountChat();
    act(() => chatH.emit?.({ type: "error", message: "ACP restore unavailable: session_id=s1: method=Load rejected" }));
    expect(screen.getByText("Couldn’t restore the agent session.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    fireEvent.click(screen.getByRole("button", { name: "Start fresh" }));
    expect(transport.retryRestore).toHaveBeenCalledOnce();
    expect(transport.startFresh).toHaveBeenCalledOnce();
  });

  it("keeps transcript events replayed before ready", () => {
    vi.restoreAllMocks();
    vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation((_h, c) => {
      c.onEvent({ type: "message", role: "agent", text: "Earlier reply", itemId: "a1" });
      c.onEvent({ type: "turn_end", stopReason: "end_turn" });
      c.onReady("auto");
      return transport;
    });
    mountChat();
    expect(screen.getByTestId("session-message-agent")).toHaveTextContent("Earlier reply");
  });

  it.each([
    { promptsBlocked: undefined, sendEnabled: true },
    { promptsBlocked: true, sendEnabled: false },
  ])("shows transcriptError and gates Send when promptsBlocked=$promptsBlocked", ({ promptsBlocked, sendEnabled }) => {
    vi.restoreAllMocks();
    vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation((_h, c) => {
      c.onSnapshot?.({ type: "snapshot", protocolVersion: 2, cursor: 0, model: "auto", turnState: "idle", reset: false, transcriptError: "activity report failed", ...(promptsBlocked ? { promptsBlocked: true } : {}) });
      c.onReady("auto");
      return transport;
    });
    mountChat();
    fireEvent.change(screen.getByLabelText("Message"), { target: { value: "Ship it" } });
    expect(screen.getByTestId("session-transcript-notice")).toHaveTextContent("activity report failed");
    expect(screen.getByRole("button", { name: "Send" })).toHaveProperty("disabled", !sendEnabled);
  });

  it("does not open Diff Review or go back on a left swipe", async () => {
    vi.useFakeTimers();
    const onOpenDiff = vi.fn();
    const onBack = vi.fn();
    mountChat({ onOpenDiff, onBack });
    const root = screen.getByTestId("session-chat");
    Object.defineProperty(root, "clientWidth", { value: 390, configurable: true });
    fireEvent.touchStart(root, { changedTouches: [{ clientX: 200, clientY: 40 }] });
    fireEvent.touchMove(root, { changedTouches: [{ clientX: 120, clientY: 42 }] });
    fireEvent.touchEnd(root, { changedTouches: [{ clientX: 120, clientY: 42 }] });
    await act(async () => { await vi.advanceTimersByTimeAsync(PAGE_SETTLE_MS + 50); });
    expect(onOpenDiff).not.toHaveBeenCalled();
    expect(onBack).not.toHaveBeenCalled();
    vi.useRealTimers();
  });

  it.each([
    { name: "goes back when swiping right without active highlighting", select: "none" as const, called: true },
    { name: "#1051 does not go back when highlighting activates after touchstart", select: "after" as const, called: false },
    { name: "does not go back when swiping right with active highlighting", select: "before" as const, called: false },
  ])("$name", async ({ select, called }) => {
    vi.useFakeTimers();
    const onBack = vi.fn();
    mountChat({ onBack });
    await swipeRightOnTranscript(onBack, select);
    expect(onBack).toHaveBeenCalledTimes(called ? 1 : 0);
    vi.useRealTimers();
  });

  it("closes the task details sheet when Drop confirm arms (#947)", () => {
    const { rerender } = mountChat({ pendingConfirmAction: null });
    fireEvent.click(screen.getByTestId("session-details"));
    expect(screen.getByTestId("task-details-sheet")).toBeInTheDocument();
    rerender(<ChatWithSheet pendingConfirmAction="drop" />);
    expect(screen.queryByTestId("task-details-sheet")).not.toBeInTheDocument();
  });
});

describe("ChatSurface detail refetch", () => {
  let restoreScrollIntoView: (() => void) | undefined;
  beforeEach(() => { prepareChatSurface(); restoreScrollIntoView = installTranscriptScrollIntoViewMock(); });
  afterEach(() => { restoreScrollIntoView?.(); });

  it("keeps the reader's place and loaded history when a failed refetch goes stale and recovers (#1446)", () => {
    const { rerender } = mountChat({ detailStatus: "ready" });
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 2400, 400, -1920);
    fireEvent.scroll(thread);
    for (let i = 0; i < 4; i += 1) send({ type: "message", role: "agent", text: `Earlier ${i}`, itemId: `a${i}` });
    scrollThreadToHistory(thread, -1920);
    fireEvent.scroll(thread);
    expect(screen.getByTestId("session-jump")).toBeInTheDocument();
    const visibleBefore = screen.getAllByTestId(/^session-message-/).length;
    rerender(<ChatWithSheet detailStatus="stale" />);
    rerender(<ChatWithSheet detailStatus="ready" />);
    flushRaf();
    expect((screen.getByTestId("session-thread") as HTMLDivElement).scrollTop).toBe(-1920);
    expect(screen.getAllByTestId(/^session-message-/).length).toBe(visibleBefore);
    expect(screen.getByTestId("session-jump")).toBeInTheDocument();
  });
});