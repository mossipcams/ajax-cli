import { describe, it, expect, vi, afterEach } from "vitest";
import { fireEvent, screen, act, waitFor, render } from "@testing-library/react";
import ChatSurface from "../ChatSurface";
import taskDetail from "@/fixtures/task-detail.json";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import {
  mountChat, prepareChatSurface, send, transport, flushRaf, ChatWithSheet, chatH, stylesSource,
} from "../ChatSurface.testHarness";
import {
  expectThreadAtLiveEdge, expectThreadAwayFromLiveEdge, installTranscriptScrollIntoViewMock,
  liveEdgeScrollTop, scrollThreadToHistory, stubScrollMetrics,
} from "./transcriptLayout.testHelpers";
import { transcriptAtLiveEdge } from "@/shared/lib/sessionViewport";
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  sessionStorage.clear();
});

let chatView: ReturnType<typeof mountChat> | undefined;
function remountChat(overrides: Parameters<typeof mountChat>[0] = {}) {
  chatView?.unmount();
  prepareChatSurface();
  chatView = mountChat(overrides);
  return chatView;
}

function withScroller(test: () => void) {
  prepareChatSurface();
  const restore = installTranscriptScrollIntoViewMock();
  try { test(); } finally { restore?.(); }
}

function tapAt(target: Element) {
  fireEvent.touchStart(target, { touches: [{ clientX: 100, clientY: 200 }], changedTouches: [{ clientX: 100, clientY: 200 }] });
  fireEvent.touchEnd(target, { touches: [], changedTouches: [{ clientX: 100, clientY: 200 }] });
}

function loadRecentSnapshot() {
  act(() => chatH.snapshot?.({
    type: "snapshot", protocolVersion: 2, cursor: 500, model: "auto",
    turnState: "idle", reset: true, transcriptFrom: 500, transcriptFloor: 0,
    transcript: [{ cursor: 500, event: { type: "message", role: "user", text: "Recent message", itemId: "recent" } }],
  }));
}

describe("ChatScroller integration", () => {
  it("manages composer focus across thread, page, and hotbar gestures", () => {
    withScroller(() => {
      remountChat();
      const composer = screen.getByLabelText("Message");
      composer.focus();
      fireEvent.pointerDown(screen.getByTestId("session-thread"));
      expect(composer).toHaveFocus();
      tapAt(screen.getByTestId("session-thread"));
      expect(composer).not.toHaveFocus();
      composer.focus();
      tapAt(screen.getByTestId("session-chat"));
      expect(composer).not.toHaveFocus();

      chatView?.unmount();
      prepareChatSurface();
      const detail = taskDetail as BrowserTaskDetail;
      const view = render(<ChatSurface handle={null} detail={detail} detailStatus="ready" />);
      view.rerender(<ChatSurface handle="web/fix-login" detail={detail} detailStatus="ready" />);
      screen.getByLabelText("Message").focus();
      tapAt(screen.getByTestId("session-thread"));
      expect(screen.getByLabelText("Message")).not.toHaveFocus();
      view.unmount();

      remountChat();
      screen.getByLabelText("Message").focus();
      const hotbar = screen.getByTestId("session-composer-hotbar");
      const gap = document.createElement("span");
      hotbar.appendChild(gap);
      const gapEvent = new TouchEvent("touchstart", { cancelable: true, bubbles: true });
      Object.defineProperty(gapEvent, "target", { value: gap, configurable: true });
      const gapSpy = vi.spyOn(gapEvent, "preventDefault");
      hotbar.dispatchEvent(gapEvent);
      expect(gapSpy).toHaveBeenCalledOnce();
      expect(screen.getByLabelText("Message")).toHaveFocus();
      const sendButton = screen.getByRole("button", { name: "Send" });
      const sendEvent = new TouchEvent("touchstart", { cancelable: true, bubbles: true });
      Object.defineProperty(sendEvent, "target", { value: sendButton, configurable: true });
      const sendSpy = vi.spyOn(sendEvent, "preventDefault");
      sendButton.dispatchEvent(sendEvent);
      expect(sendSpy).not.toHaveBeenCalled();
      fireEvent.pointerDown(sendButton);
      fireEvent.change(screen.getByLabelText("Message"), { target: { value: "hello" } });
      fireEvent.click(sendButton);
      expect(transport.sendPrompt).toHaveBeenCalledOnce();
    });
  });

  it("pins, preserves, and follows the live edge (#1632)", () => {
    withScroller(() => {
      remountChat();
      const thread = screen.getByTestId("session-thread");
      expect(thread).toContainElement(screen.getByTestId("session-thread-inner"));
      const rule = stylesSource.match(/\.session-thread\s*\{([^}]*)\}/)?.[1] ?? "";
      expect(rule).toMatch(/flex-direction:\s*column-reverse/);
      const innerRule = stylesSource.match(/\.session-thread-inner\s*\{([^}]*)\}/)?.[1] ?? "";
      expect(innerRule).not.toMatch(/column-reverse/);
      expect(innerRule).toMatch(/flex-direction:\s*column/);
      expect(innerRule).toMatch(/flex:\s*0 0 auto/);

      send({ type: "message", role: "agent", text: "First", itemId: "a1" });
      stubScrollMetrics(thread as HTMLDivElement, 1400, 400, -200);
      send({ type: "message", role: "agent", text: "Streaming chunk", itemId: "a2" });
      expectThreadAtLiveEdge(thread as HTMLDivElement);

      remountChat();
      const away = screen.getByTestId("session-thread") as HTMLDivElement;
      send({ type: "message", role: "agent", text: "First", itemId: "a1" });
      stubScrollMetrics(away, 2000, 400, -1480);
      fireEvent.scroll(away);
      const before = away.scrollTop;
      send({ type: "message", role: "agent", text: "Second", itemId: "a2" });
      expect(away.scrollTop).toBe(before);
      expectThreadAwayFromLiveEdge(away);

      const resizeCallbacks: ResizeObserverCallback[] = [];
      vi.stubGlobal("ResizeObserver", class { constructor(cb: ResizeObserverCallback) { resizeCallbacks.push(cb); } observe() {} disconnect() {} });
      remountChat();
      const resizeThread = screen.getByTestId("session-thread") as HTMLDivElement;
      stubScrollMetrics(resizeThread, 1400, 400, -200);
      act(() => resizeCallbacks.forEach((cb) => cb([{ target: resizeThread } as ResizeObserverEntry], {} as ResizeObserver)));
      expectThreadAtLiveEdge(resizeThread);

      const mutationCallbacks: MutationCallback[] = [];
      vi.stubGlobal("MutationObserver", class { constructor(cb: MutationCallback) { mutationCallbacks.push(cb); } observe() {} disconnect() {} });
      remountChat();
      const mutationThread = screen.getByTestId("session-thread") as HTMLDivElement;
      stubScrollMetrics(mutationThread, 1500, 400, -300);
      act(() => mutationCallbacks.at(-1)?.([], {} as MutationObserver));
      expectThreadAtLiveEdge(mutationThread);

      remountChat();
      send({ type: "message", role: "agent", text: "Only message", itemId: "a1" });
      expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();
      send({ type: "turn_end", stopReason: "end_turn" });
      const jumpThread = screen.getByTestId("session-thread") as HTMLDivElement;
      stubScrollMetrics(jumpThread, 2000, 400, -1480);
      fireEvent.scroll(jumpThread);
      expect(screen.getByTestId("session-jump")).toBeInTheDocument();
      fireEvent.click(screen.getByTestId("session-jump"));
      expectThreadAtLiveEdge(jumpThread);
      expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();

      remountChat();
      send({ type: "message", role: "user", text: "Hello transcript", itemId: "u1" });
      expect(screen.getByRole("log", { name: "Conversation" })).toContainElement(screen.getByText("Hello transcript"));
    });
  });

  it("lands, re-pins, and first-paints on the live edge (#1065 #1042)", () => {
    withScroller(() => {
      chatH.autoReady = false;
      remountChat();
      let thread = screen.getByTestId("session-thread") as HTMLDivElement;
      Object.defineProperty(thread, "clientHeight", { configurable: true, value: 400 });
      for (let i = 0; i < 6; i += 1) {
        send({ type: "message", role: "user", text: `Question ${i}`, itemId: `u${i}` });
        send({ type: "message", role: "agent", text: `Answer ${i}. ${"Padding ".repeat(40)}`, itemId: `a${i}` });
        stubScrollMetrics(thread, 3200, 400, thread.scrollTop);
      }
      send({ type: "turn_end", stopReason: "end_turn" });
      act(() => chatH.ready?.("auto"));
      flushRaf();
      expectThreadAtLiveEdge(thread);
      expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();

      const { rerender } = remountChat({ detailStatus: "loading" });
      thread = screen.getByTestId("session-thread") as HTMLDivElement;
      stubScrollMetrics(thread, 2400, 400, -1920);
      fireEvent.scroll(thread);
      for (let i = 0; i < 4; i += 1) send({ type: "message", role: "agent", text: `Earlier ${i}`, itemId: `a${i}` });
      scrollThreadToHistory(thread, -1920);
      fireEvent.scroll(thread);
      expect(screen.getByTestId("session-jump")).toBeInTheDocument();
      rerender(<ChatWithSheet detailStatus="ready" />);
      flushRaf();
      expectThreadAtLiveEdge(thread);
      expect(screen.queryByTestId("session-jump")).not.toBeInTheDocument();

      chatH.autoReady = false;
      remountChat();
      thread = screen.getByTestId("session-thread") as HTMLDivElement;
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

  it("retries failed fetch and reveals paged history locally", async () => {
    prepareChatSurface();
    const fetchImpl = vi.fn<typeof fetch>()
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce(new Response(JSON.stringify({
        protocolVersion: 2, from: 0, floor: 0,
        events: [{ type: "event", protocolVersion: 2, cursor: 0, payload: {
          type: "message", role: "user", text: "Earlier message", itemId: "earlier",
        } }],
      })));
    vi.stubGlobal("fetch", fetchImpl);
    const view = mountChat();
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
    expect(fetchImpl).toHaveBeenCalledTimes(2);
    view.unmount();

    prepareChatSurface();
    fetchImpl.mockClear();
    fetchImpl.mockResolvedValue(new Response(JSON.stringify({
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