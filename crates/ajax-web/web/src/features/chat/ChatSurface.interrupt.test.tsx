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

  it("hides the host echo of a queued message until it is dispatched", () => {
    mountChat();
    queueDuringTurn();
    const queuedId = transport.sendPrompt.mock.results[1]?.value;
    expect(queuedId).toBe("cmid-1");
    send({ type: "message", role: "user", itemId: `u:${queuedId}`, text: "next" });
    expect(screen.getByTestId("session-queued")).toHaveTextContent("next");
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(0);
    act(() => { chatH.emit?.({ type: "turn_end", stopReason: "end_turn" }); });
    flushRaf();
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(1);
    expect(transport.sendPrompt).toHaveBeenCalledTimes(2);
  });

  it("matches queued echoes by client message id, not text", () => {
    mountChat();
    typeComposer("same");
    send(wireTool("t1"));
    typeComposer("same");
    send({ type: "message", role: "user", itemId: "u:cmid-1", text: "same" });
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("same"))).toHaveLength(1);
    expect(screen.getByTestId("session-queued")).toHaveTextContent("same");
    act(() => { chatH.emit?.({ type: "turn_end", stopReason: "end_turn" }); });
    flushRaf();
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("same"))).toHaveLength(2);
  });

  it("head Stop withdraws a staged message, cancels, and restores it unsent", () => {
    mountChat();
    queueDuringTurn();
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledExactlyOnceWith("cmid-1");
    expect(transport.sendCancel).toHaveBeenCalledExactlyOnceWith(false);
    expect(transport.withdrawQueuedPrompt.mock.invocationCallOrder[0]).toBeLessThan(transport.sendCancel.mock.invocationCallOrder[0]);
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Message")).toHaveValue("next");
    expect(transport.sendPrompt).toHaveBeenCalledTimes(2);
  });

  it("head Stop keeps existing draft text below the restored staged text", () => {
    mountChat();
    queueDuringTurn();
    fireEvent.change(screen.getByLabelText("Message"), { target: { value: "existing" } });
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledExactlyOnceWith("cmid-1");
    expect(transport.sendCancel).toHaveBeenCalledExactlyOnceWith(false);
    expect(screen.getByLabelText("Message")).toHaveValue("next\nexisting");
    expect(transport.sendPrompt).toHaveBeenCalledTimes(2);
  });

  it("head Stop with nothing staged cancels with keepQueue as before", () => {
    mountChat();
    typeComposer("first");
    send(wireTool("t1"));
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(transport.withdrawQueuedPrompt).not.toHaveBeenCalled();
    expect(transport.sendCancel).toHaveBeenCalledExactlyOnceWith(true);
  });

  it("empty submit while queued still stops and sends without withdrawing", () => {
    mountChat();
    queueDuringTurn();
    fireEvent.keyDown(screen.getByLabelText("Message"), { key: "Enter" });
    expect(transport.withdrawQueuedPrompt).not.toHaveBeenCalled();
    expect(transport.sendCancel).toHaveBeenCalledExactlyOnceWith(true);
    expect(screen.getByTestId("session-queued")).toHaveTextContent("Stopping…");
    expect(transport.sendPrompt).toHaveBeenCalledTimes(2);
  });

  it("head Stop removes the host echo of a withdrawn queued message", () => {
    mountChat();
    queueDuringTurn();
    send({ type: "message", role: "agent", itemId: "a1", text: "working" });
    send({ type: "message", role: "user", itemId: "u:cmid-1", text: "next" });
    send({ type: "message", role: "agent", itemId: "a2", text: "still working" });
    send({ type: "message", role: "user", itemId: "u:other", text: "next" });
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(1);
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledExactlyOnceWith("cmid-1");
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(1);
  });

  it("Edit removes the host echo of a withdrawn queued message", () => {
    mountChat();
    queueDuringTurn();
    send({ type: "message", role: "agent", itemId: "a1", text: "working" });
    send({ type: "message", role: "user", itemId: "u:cmid-1", text: "next" });
    send({ type: "message", role: "agent", itemId: "a2", text: "still working" });
    send({ type: "message", role: "user", itemId: "u:other", text: "next" });
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledExactlyOnceWith("cmid-1");
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(1);
  });

  it("Remove removes the host echo of a withdrawn queued message", () => {
    mountChat();
    queueDuringTurn();
    send({ type: "message", role: "agent", itemId: "a1", text: "working" });
    send({ type: "message", role: "user", itemId: "u:cmid-1", text: "next" });
    send({ type: "message", role: "agent", itemId: "a2", text: "still working" });
    send({ type: "message", role: "user", itemId: "u:other", text: "next" });
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledExactlyOnceWith("cmid-1");
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("session-message-user").filter((t) => t.textContent?.includes("next"))).toHaveLength(1);
  });
});
