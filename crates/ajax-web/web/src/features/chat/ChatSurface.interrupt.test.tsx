import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, screen } from "@testing-library/react";
import { chatH, flushRaf, mountChat, prepareChatSurface, send, transport, typeComposer } from "./ChatSurface.testHarness";

const wireTool = (callId: string) => ({ type: "tool_call" as const, callId, title: "Bash", kind: "execute", status: "in_progress" });
const queueDuringTurn = (next = "next") => { typeComposer("first"); send(wireTool("t1")); typeComposer(next); };

beforeEach(() => {
  prepareChatSurface();
  let nextId = 0;
  transport.sendPrompt.mockImplementation(() => `cmid-${nextId++}`);
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); localStorage.clear(); sessionStorage.clear(); });

describe("ChatSurface interruption", () => {
  it("releases Stop & send when cancellation and the next turn arrive in one render (#1578)", () => {
    mountChat();
    queueDuringTurn();
    fireEvent.keyDown(screen.getByLabelText("Message"), { key: "Enter" });
    expect(transport.sendCancel).toHaveBeenCalledExactlyOnceWith(true);
    expect(screen.getByTestId("session-queued")).toHaveTextContent("Stopping…");
    act(() => { chatH.emit?.({ type: "turn_end", stopReason: "cancelled" }); chatH.emit?.(wireTool("t2")); });
    flushRaf();
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Queue" })).toBeInTheDocument();
    expect(screen.getByTestId("session-note-info")).toHaveTextContent("Stopped");
    expect(transport.sendPrompt).toHaveBeenCalledTimes(2);
    transport.sendPrompt.mockClear();
    typeComposer("during");
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("during", [], undefined);
    expect(screen.getByTestId("session-queued")).not.toHaveTextContent("Stopping…");
  });

  it("releases a queued prompt when normal completion and the next turn arrive together", () => {
    mountChat();
    queueDuringTurn();
    act(() => { chatH.emit?.({ type: "turn_end", stopReason: "end_turn" }); chatH.emit?.(wireTool("t2")); });
    flushRaf();
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.queryByText("Stopped")).not.toBeInTheDocument();
    transport.sendPrompt.mockClear();
    typeComposer("during");
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("during", [], undefined);
  });

  it("holds a restored queue through mount replay until the live turn ends", () => {
    localStorage.setItem("ajax.web.session.composer.queue.web%2Ffix-login", JSON.stringify({ text: "restored", clientMessageId: "cmid-restored" }));
    mountChat();
    act(() => { chatH.emit?.({ type: "turn_end", stopReason: "end_turn" }); chatH.emit?.(wireTool("t1")); });
    flushRaf();
    expect(screen.getByTestId("session-queued")).toHaveTextContent("restored");
    expect(transport.sendPrompt).not.toHaveBeenCalled();
    act(() => { chatH.emit?.({ type: "turn_end", stopReason: "end_turn" }); chatH.emit?.(wireTool("t2")); });
    flushRaf();
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(transport.sendPrompt).not.toHaveBeenCalled();
  });

  it("shows a released queued follow-up as a pending turn without re-sending or duplicating the echo (#1612)", () => {
    mountChat();
    queueDuringTurn();
    expect(screen.getByTestId("session-queued")).toHaveTextContent("next");
    const clientMessageId = transport.sendPrompt.mock.results[1]?.value;
    expect(clientMessageId).toBe("cmid-1");
    act(() => { chatH.emit?.({ type: "turn_end", stopReason: "end_turn" }); });
    flushRaf();
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    const nextTurns = () => screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"));
    expect(nextTurns()).toHaveLength(1);
    expect(nextTurns()[0]).toHaveTextContent("Sending…");
    expect(transport.sendPrompt).toHaveBeenCalledTimes(2);
    send({ type: "user_message", itemId: `u:${clientMessageId}`, text: "next" });
    expect(nextTurns()).toHaveLength(1);
    expect(transport.sendPrompt).toHaveBeenCalledTimes(2);
  });
});