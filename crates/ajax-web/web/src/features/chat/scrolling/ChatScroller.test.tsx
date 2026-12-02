import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { fireEvent, screen, act, waitFor, render } from "@testing-library/react";
import ChatSurface from "../ChatSurface";
import taskDetail from "@/fixtures/task-detail.json";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import { mountChat, prepareChatSurface, send, transport, flushRaf, ChatWithSheet, chatH } from "../ChatSurface.testHarness";
import { stylesSource } from "../ChatSurface.testHarness";
import {
  expectThreadAtLiveEdge,
  expectThreadAwayFromLiveEdge,
  installTranscriptScrollIntoViewMock,
  liveEdgeScrollTop,
  scrollThreadToHistory,
  stubScrollMetrics,
} from "./transcriptLayout.testHelpers";
import { transcriptAtLiveEdge } from "@/shared/lib/sessionViewport";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  sessionStorage.clear();
});

describe("ChatScroller integration", () => {
  let restoreScrollIntoView: (() => void) | undefined;

  beforeEach(() => {
    prepareChatSurface();
    restoreScrollIntoView = installTranscriptScrollIntoViewMock();
  });

  afterEach(() => {
    restoreScrollIntoView?.();
  });

  function tapAt(target: Element, clientX = 100, clientY = 200) {
    fireEvent.touchStart(target, {
      touches: [{ clientX, clientY }],
      targetTouches: [{ clientX, clientY }],
      changedTouches: [{ clientX, clientY }],
    });
    fireEvent.touchEnd(target, {
      touches: [],
      changedTouches: [{ clientX, clientY }],
    });
  }

  it("does not blur the composer on pointerdown alone on the thread", () => {
    mountChat();
    const composer = screen.getByLabelText("Message");
    composer.focus();
    fireEvent.pointerDown(screen.getByTestId("session-thread"));
    expect(composer).toHaveFocus();
  });

  it("blurs the composer when tapping the transcript scroller", () => {
    mountChat();
    const composer = screen.getByLabelText("Message");
    composer.focus();
    tapAt(screen.getByTestId("session-thread"));
    expect(composer).not.toHaveFocus();
  });

  it("blurs the composer when tapping the transcript after handle mounts from null", () => {
    const detail = taskDetail as BrowserTaskDetail;
    const { rerender } = render(
      <ChatSurface handle={null} detail={detail} detailStatus="ready" />,
    );
    rerender(<ChatSurface handle="web/fix-login" detail={detail} detailStatus="ready" />);
    const composer = screen.getByLabelText("Message");
    composer.focus();
    tapAt(screen.getByTestId("session-thread"));
    expect(composer).not.toHaveFocus();
  });

  it("blurs the composer when tapping dead space on the session page below the thread", () => {
    mountChat();
    const composer = screen.getByLabelText("Message");
    composer.focus();
    tapAt(screen.getByTestId("session-chat"));
    expect(composer).not.toHaveFocus();
  });

  it("does not blur the composer when tapping hotbar dead space", () => {
    mountChat();
    const composer = screen.getByLabelText("Message");
    composer.focus();
    const hotbar = screen.getByTestId("session-composer-hotbar");
    const gap = document.createElement("span");
    gap.className = "hotbar-gap-probe";
    hotbar.appendChild(gap);

    const event = new TouchEvent("touchstart", { cancelable: true, bubbles: true });
    Object.defineProperty(event, "target", { value: gap, configurable: true });
    const preventDefault = vi.spyOn(event, "preventDefault");
    hotbar.dispatchEvent(event);

    expect(preventDefault).toHaveBeenCalledOnce();
    expect(composer).toHaveFocus();
  });

  it("does not blur the composer when tapping a hotbar action", () => {
    mountChat();
    const composer = screen.getByLabelText("Message");
    composer.focus();
    const sendButton = screen.getByRole("button", { name: "Send" });
    const event = new TouchEvent("touchstart", { cancelable: true, bubbles: true });
    Object.defineProperty(event, "target", { value: sendButton, configurable: true });
    const preventDefault = vi.spyOn(event, "preventDefault");
    sendButton.dispatchEvent(event);

    expect(preventDefault).not.toHaveBeenCalled();
    fireEvent.pointerDown(sendButton);
    expect(composer).toHaveFocus();
  });

  it("still submits from Send after hotbar focus retention", () => {
    mountChat();
    const composer = screen.getByLabelText("Message");
    composer.focus();
    fireEvent.change(composer, { target: { value: "hello" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(transport.sendPrompt).toHaveBeenCalledOnce();
  });

  it("follows the live edge on new items while pinned", () => {
    mountChat();
    send({ type: "message", role: "agent", text: "First", itemId: "a1" });
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 1400, 400, -200);

    send({ type: "message", role: "agent", text: "Streaming chunk", itemId: "a2" });
    expectThreadAtLiveEdge(thread);
  });

  it("does not yank history readers when transcript grows", () => {
    mountChat();
    send({ type: "message", role: "agent", text: "First", itemId: "a1" });
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 2000, 400, -1480);
    fireEvent.scroll(thread);

    const before = thread.scrollTop;
    send({ type: "message", role: "agent", text: "Second", itemId: "a2" });
    expect(thread.scrollTop).toBe(before);
    expectThreadAwayFromLiveEdge(thread);
  });

  it("follows the live edge on thread resize while pinned", () => {
    const resizeCallbacks: ResizeObserverCallback[] = [];
    class MockResizeObserver {
      private readonly callback: ResizeObserverCallback;
      constructor(callback: ResizeObserverCallback) {
        this.callback = callback;
        resizeCallbacks.push(callback);
      }
      observe() {}
      disconnect() {}
    }
    vi.stubGlobal("ResizeObserver", MockResizeObserver);

    mountChat();
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 1400, 400, -200);

    act(() => {
      for (const callback of resizeCallbacks) {
        callback([{ target: thread } as ResizeObserverEntry], {} as ResizeObserver);
      }
    });

    expectThreadAtLiveEdge(thread);
  });

  it("follows the live edge on transcript DOM mutations while pinned", () => {
    const mutationCallbacks: MutationCallback[] = [];
    class MockMutationObserver {
      private readonly callback: MutationCallback;
      constructor(callback: MutationCallback) {
        this.callback = callback;
        mutationCallbacks.push(callback);
      }
      observe() {}
      disconnect() {}
    }
    vi.stubGlobal("MutationObserver", MockMutationObserver);

    mountChat();
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 1500, 400, -300);

    act(() => {
      mutationCallbacks.at(-1)?.([], {} as MutationObserver);
    });

    expectThreadAtLiveEdge(thread);
  });

  it("anchors the live edge via a column-reverse outer thread", () => {
    mountChat();
    const thread = screen.getByTestId("session-thread");
    const inner = screen.getByTestId("session-thread-inner");
    expect(thread).toContainElement(inner);
    const rule = stylesSource.match(/\.session-thread\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(rule).toMatch(/flex-direction:\s*column-reverse/);
    const innerRule =
      stylesSource.match(/\.session-thread-inner\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(innerRule).not.toMatch(/column-reverse/);
    expect(innerRule).toMatch(/flex-direction:\s*column/);
    expect(innerRule).toMatch(/flex:\s*0 0 auto/);
  });

  it("renders the transcript as a Conversation log (#1632)", () => {
    mountChat();
    send({ type: "message", role: "user", text: "Hello transcript", itemId: "u1" });
    const log = screen.getByRole("log", { name: "Conversation" });
    expect(log).toContainElement(screen.getByText("Hello transcript"));
  });
});

describe("Jump to latest", () => {
  let restoreScrollIntoView: (() => void) | undefined;

  beforeEach(() => {
    prepareChatSurface();
    restoreScrollIntoView = installTranscriptScrollIntoViewMock();
  });

  afterEach(() => {
    restoreScrollIntoView?.();
  });

  function scrollAway() {
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 2000, 400, -1480);
    fireEvent.scroll(thread);
    return thread;
  }

  it("offers the way back whenever the reader is away from the live edge", () => {
    mountChat();
    send({ type: "message", role: "agent", text: "Only message", itemId: "a1" });
    send({ type: "turn_end", stopReason: "end_turn" });
    scrollAway();

    expect(screen.getByTestId("session-jump")).toBeInTheDocument();
  });

  it("takes the reader back to the live edge and stands down", () => {
    mountChat();
    send({ type: "message", role: "agent", text: "Only message", itemId: "a1" });
    const thread = scrollAway();

    fireEvent.click(screen.getByTestId("session-jump"));

    expectThreadAtLiveEdge(thread);
    expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();
  });

  it("stays out of the way at the live edge", () => {
    mountChat();
    send({ type: "message", role: "agent", text: "Only message", itemId: "a1" });

    expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();
  });
});

describe("task open positioning (#1065)", () => {
  let restoreScrollIntoView: (() => void) | undefined;

  beforeEach(() => {
    prepareChatSurface();
    restoreScrollIntoView = installTranscriptScrollIntoViewMock();
  });

  afterEach(() => {
    restoreScrollIntoView?.();
  });

  it("lands on the live edge after cached transcript hydrates (#1065)", () => {
    chatH.autoReady = false;
    mountChat();
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    Object.defineProperty(thread, "clientHeight", { configurable: true, value: 400 });

    for (let i = 0; i < 6; i += 1) {
      send({ type: "message", role: "user", text: `Question ${i}`, itemId: `u${i}` });
      send({
        type: "message",
        role: "agent",
        text: `Answer ${i}. ${"Padding ".repeat(40)}`,
        itemId: `a${i}`,
      });
      stubScrollMetrics(thread, 3200, 400, thread.scrollTop);
    }

    send({ type: "turn_end", stopReason: "end_turn" });
    act(() => chatH.ready?.("auto"));
    flushRaf();

    expectThreadAtLiveEdge(thread);
    expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();
  });

  it("re-pins to the live edge when session identity changes on task open", () => {
    const { rerender } = mountChat({ detailStatus: "loading" });
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 2400, 400, -1920);
    fireEvent.scroll(thread);

    for (let i = 0; i < 4; i += 1) {
      send({ type: "message", role: "agent", text: `Earlier ${i}`, itemId: `a${i}` });
    }
    scrollThreadToHistory(thread, -1920);
    fireEvent.scroll(thread);
    expect(screen.getByTestId("session-jump")).toBeInTheDocument();

    rerender(<ChatWithSheet detailStatus="ready" />);
    flushRaf();

    expectThreadAtLiveEdge(thread);
    expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();
  });

  it("first paint pins to the live edge via stick-to-bottom scrollTop (#1042)", () => {
    chatH.autoReady = false;
    mountChat();
    const thread = screen.getByTestId("session-thread") as HTMLDivElement;
    stubScrollMetrics(thread, 3200, 400, 0);

    for (let i = 0; i < 8; i += 1) {
      send({ type: "message", role: "agent", text: `Line ${i}. ${"x".repeat(80)}`, itemId: `a${i}` });
      stubScrollMetrics(thread, 3200, 400, thread.scrollTop);
    }

    act(() => chatH.ready?.("auto"));
    flushRaf();

    expect(transcriptAtLiveEdge(thread)).toBe(true);
    expect(thread.scrollTop).toBe(liveEdgeScrollTop(thread.scrollHeight, thread.clientHeight));
  });
});


describe("server history controls", () => {
  beforeEach(() => prepareChatSurface());

  function loadRecentSnapshot() {
    act(() => chatH.snapshot?.({
      type: "snapshot", protocolVersion: 2, cursor: 500, model: "auto",
      turnState: "idle", reset: true, transcriptFrom: 500, transcriptFloor: 0,
      transcript: [{ cursor: 500, event: {
        type: "message", role: "user", text: "Recent message", itemId: "recent",
      } }],
    }));
  }

  it("shows the retry label after failure and uses the same button to load history", async () => {
    const fetchImpl = vi.fn<typeof fetch>()
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce(new Response(JSON.stringify({
        protocolVersion: 2, from: 0, floor: 0,
        events: [{ type: "event", protocolVersion: 2, cursor: 0, payload: {
          type: "message", role: "user", text: "Earlier message", itemId: "earlier",
        } }],
      })));
    vi.stubGlobal("fetch", fetchImpl);
    mountChat();
    loadRecentSnapshot();
    const button = screen.getByTestId("session-load-earlier");
    expect(button).toHaveTextContent("Load earlier");
    fireEvent.click(button);
    await waitFor(() => expect(button).toHaveTextContent("Couldn't load earlier messages — tap to retry"));
    expect(screen.getByText("Recent message")).toBeInTheDocument();
    expect(screen.queryByText("Earlier message")).not.toBeInTheDocument();
    expect(screen.getByTestId("session-load-earlier")).toBe(button);
    fireEvent.click(button);
    expect(await screen.findByText("Earlier message")).toBeInTheDocument();
    expect(screen.getByText("Recent message")).toBeInTheDocument();
    expect(screen.queryByTestId("session-load-earlier")).not.toBeInTheDocument();
    expect(fetchImpl).toHaveBeenCalledTimes(2);
  });

  it("reveals one batch from a fetched page and reveals its remainder locally", async () => {
    const fetchImpl = vi.fn<typeof fetch>().mockResolvedValue(new Response(JSON.stringify({
      protocolVersion: 2, from: 0, floor: 0,
      events: Array.from({ length: 200 }, (_, index) => ({
        type: "event", protocolVersion: 2, cursor: index,
        payload: { type: "message", role: "user", text: `Earlier row ${index}`, itemId: `older-${index}` },
      })),
    })));
    vi.stubGlobal("fetch", fetchImpl);
    mountChat();
    loadRecentSnapshot();
    fireEvent.click(screen.getByTestId("session-load-earlier"));
    await waitFor(() => expect(screen.getAllByText(/^Earlier row /)).toHaveLength(100));
    expect(screen.queryByText("Earlier row 99")).not.toBeInTheDocument();
    expect(screen.getByText("Earlier row 100")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("session-load-earlier"));
    expect(screen.getAllByText(/^Earlier row /)).toHaveLength(200);
    expect(screen.getByText("Earlier row 0")).toBeInTheDocument();
    expect(screen.getByText("Recent message")).toBeInTheDocument();
    expect(screen.queryByTestId("session-load-earlier")).not.toBeInTheDocument();
    expect(fetchImpl).toHaveBeenCalledOnce();
  });
});
