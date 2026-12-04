import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { fireEvent, screen, act, render } from "@testing-library/react";
import { SWIPE_PAGE_COMMIT_MS } from "@/shared/hooks/useSwipePageTransition";
import * as webSessionTransport from "./session/transport/public";
import {
  ChatWithSheet,
  chatH,
  flushRaf,
  mountChat,
  prepareChatSurface,
  send,
  transport,
} from "./ChatSurface.testHarness";
import ChatSurface from "./ChatSurface";
import {
  installTranscriptScrollIntoViewMock,
  scrollThreadToHistory,
  stubScrollMetrics,
} from "./scrolling/transcriptLayout.testHelpers";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  sessionStorage.clear();
});

describe("ChatSurface smoke", () => {
  beforeEach(() => {
    prepareChatSurface();
  });

  it("keeps replayed chat history when the session becomes ready", () => {
    chatH.autoReady = false;
    mountChat();
    send({ type: "message", role: "user", text: "Prior question", itemId: "u1" });
    send({ type: "message", role: "agent", text: "Prior answer", itemId: "a1" });
    send({ type: "turn_end", stopReason: "end_turn" });

    act(() => chatH.ready?.("auto"));

    expect(screen.getByTestId("session-message-user")).toHaveTextContent("Prior question");
    expect(screen.getByTestId("session-message-agent")).toHaveTextContent("Prior answer");
  });

  it("composes the live head, transcript, and composer", () => {
    mountChat();
    expect(screen.getByTestId("session-chat")).toBeInTheDocument();
    expect(screen.getByTestId("session-head")).toBeInTheDocument();
    expect(screen.getByTestId("session-composer")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Send" })).toBeInTheDocument();
  });

  it("offers explicit recovery after restore failure", () => {
    mountChat();

    act(() =>
      chatH.emit?.({
        type: "error",
        message: "ACP restore unavailable: session_id=s1: method=Load rejected",
      }),
    );

    expect(screen.getByText("Couldn’t restore the agent session.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    fireEvent.click(screen.getByRole("button", { name: "Start fresh" }));
    expect(transport.retryRestore).toHaveBeenCalledOnce();
    expect(transport.startFresh).toHaveBeenCalledOnce();
  });

  it("docks the composer below the transcript scroller, not inside it", () => {
    mountChat();
    const chat = screen.getByTestId("session-chat");
    const surface = screen.getByTestId("session-chat-surface");
    const thread = screen.getByTestId("session-thread");
    const composer = screen.getByTestId("session-composer");
    expect(thread).not.toContainElement(composer);
    expect(chat).toContainElement(composer);
    expect(surface).toContainElement(thread);
    expect(surface).toContainElement(composer);
  });

  it("keeps transcript events replayed before ready", () => {
    vi.restoreAllMocks();
    vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation(
      (_handle, callbacks) => {
        callbacks.onEvent({
          type: "message",
          role: "agent",
          text: "Earlier reply",
          itemId: "a1",
        });
        callbacks.onEvent({ type: "turn_end", stopReason: "end_turn" });
        callbacks.onReady("auto");
        return transport;
      },
    );

    mountChat();

    expect(screen.getByTestId("session-message-agent")).toHaveTextContent("Earlier reply");
  });

  it.each([
    { promptsBlocked: undefined, sendEnabled: true },
    { promptsBlocked: true, sendEnabled: false },
  ])(
    "shows every transcriptError but gates Send only when promptsBlocked is $promptsBlocked",
    ({ promptsBlocked, sendEnabled }) => {
      vi.restoreAllMocks();
      vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation(
        (_handle, callbacks) => {
          callbacks.onSnapshot?.({
            type: "snapshot",
            protocolVersion: 2,
            cursor: 0,
            model: "auto",
            turnState: "idle",
            reset: false,
            transcriptError: "activity report failed",
            ...(promptsBlocked ? { promptsBlocked: true } : {}),
          });
          callbacks.onReady("auto");
          return transport;
        },
      );

      mountChat();
      fireEvent.change(screen.getByLabelText("Message"), { target: { value: "Ship it" } });

      expect(screen.getByTestId("session-transcript-notice")).toHaveTextContent(
        "activity report failed",
      );
      expect(screen.getByRole("button", { name: "Send" })).toHaveProperty("disabled", !sendEnabled);
    },
  );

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
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
    });
    expect(onOpenDiff).not.toHaveBeenCalled();
    expect(onBack).not.toHaveBeenCalled();
    vi.useRealTimers();
  });

  it("goes back when swiping right on transcript text without active highlighting", async () => {
    vi.useFakeTimers();
    const onBack = vi.fn();
    mountChat({ onBack });
    send({ type: "message", role: "agent", text: "Selectable answer", itemId: "a1" });
    send({ type: "turn_end", stopReason: "end_turn" });

    const root = screen.getByTestId("session-chat");
    const message = screen.getByTestId("session-message-agent");
    Object.defineProperty(root, "clientWidth", { value: 390, configurable: true });

    fireEvent.touchStart(message, { changedTouches: [{ clientX: 120, clientY: 40 }] });
    fireEvent.touchMove(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
    fireEvent.touchEnd(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
    });
    expect(onBack).toHaveBeenCalledOnce();
    vi.useRealTimers();
  });

  it("does not go back when transcript highlighting activates after touchstart (#1051)", async () => {
    vi.useFakeTimers();
    const onBack = vi.fn();
    mountChat({ onBack });
    send({ type: "message", role: "agent", text: "Selectable answer", itemId: "a1" });
    send({ type: "turn_end", stopReason: "end_turn" });

    const root = screen.getByTestId("session-chat");
    const message = screen.getByTestId("session-message-agent");
    Object.defineProperty(root, "clientWidth", { value: 390, configurable: true });

    fireEvent.touchStart(message, { changedTouches: [{ clientX: 120, clientY: 40 }] });

    const range = document.createRange();
    range.selectNodeContents(message);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);

    fireEvent.touchMove(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
    fireEvent.touchEnd(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
    });
    expect(onBack).not.toHaveBeenCalled();
    selection?.removeAllRanges();
    vi.useRealTimers();
  });

  it("does not go back when swiping right on transcript text with active highlighting", async () => {
    vi.useFakeTimers();
    const onBack = vi.fn();
    mountChat({ onBack });
    send({ type: "message", role: "agent", text: "Selectable answer", itemId: "a1" });
    send({ type: "turn_end", stopReason: "end_turn" });

    const root = screen.getByTestId("session-chat");
    const message = screen.getByTestId("session-message-agent");
    Object.defineProperty(root, "clientWidth", { value: 390, configurable: true });

    const range = document.createRange();
    range.selectNodeContents(message);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);

    fireEvent.touchStart(message, { changedTouches: [{ clientX: 120, clientY: 40 }] });
    fireEvent.touchMove(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
    fireEvent.touchEnd(message, { changedTouches: [{ clientX: 200, clientY: 42 }] });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
    });
    expect(onBack).not.toHaveBeenCalled();
    selection?.removeAllRanges();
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

  beforeEach(() => {
    prepareChatSurface();
    restoreScrollIntoView = installTranscriptScrollIntoViewMock();
  });

  afterEach(() => {
    restoreScrollIntoView?.();
  });

  it("keeps the reader's place and loaded history when a failed refetch goes stale and recovers (#1446)", () => {
    const { rerender } = mountChat({ detailStatus: "ready" });
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 2400, 400, -1920);
    fireEvent.scroll(thread);

    for (let i = 0; i < 4; i += 1) {
      send({ type: "message", role: "agent", text: `Earlier ${i}`, itemId: `a${i}` });
    }
    scrollThreadToHistory(thread, -1920);
    fireEvent.scroll(thread);
    expect(screen.getByTestId("session-jump")).toBeInTheDocument();
    const visibleBefore = screen.getAllByTestId(/^session-message-/).length;

    rerender(<ChatWithSheet detailStatus="stale" />);
    rerender(<ChatWithSheet detailStatus="ready" />);
    flushRaf();

    const recovered = screen.getByTestId("session-thread") as HTMLDivElement;
    expect(recovered.scrollTop).toBe(-1920);
    expect(screen.getAllByTestId(/^session-message-/)).toHaveLength(visibleBefore);
    expect(screen.getByTestId("session-jump")).toBeInTheDocument();
  });
});

describe("ChatSurface initial prompt", () => {
  beforeEach(() => {
    prepareChatSurface();
  });

  it("sends the initial prompt exactly once when the session connects and reports it sent", () => {
    chatH.autoReady = false;
    const onInitialPromptSent = vi.fn();
    render(
      <ChatSurface handle="web/ask-chat" detail={null} detailStatus="ready" initialPrompt="Ship it" onInitialPromptSent={onInitialPromptSent} />
    );
    expect(transport.sendPrompt).not.toHaveBeenCalled();

    act(() => chatH.ready?.("auto"));
    flushRaf();

    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("Ship it", [], undefined);
    expect(onInitialPromptSent).toHaveBeenCalledOnce();
    expect(screen.getByTestId("session-message-user")).toHaveTextContent("Ship it");
  });

  it("does not resend the initial prompt when re-rendered with the same props", () => {
    chatH.autoReady = false;
    const onInitialPromptSent = vi.fn();
    const element = (
      <ChatSurface handle="web/ask-chat" detail={null} detailStatus="ready" initialPrompt="Ship it" onInitialPromptSent={onInitialPromptSent} />
    );
    const { rerender } = render(element);

    act(() => chatH.ready?.("auto"));
    flushRaf();

    rerender(element);
    flushRaf();

    expect(transport.sendPrompt).toHaveBeenCalledOnce();
    expect(onInitialPromptSent).toHaveBeenCalledOnce();
  });

  it("sends nothing when no initial prompt is provided", () => {
    chatH.autoReady = false;
    render(<ChatSurface handle="web/ask-chat" detail={null} detailStatus="ready" />);

    act(() => chatH.ready?.("auto"));
    flushRaf();

    expect(transport.sendPrompt).not.toHaveBeenCalled();
  });
});
