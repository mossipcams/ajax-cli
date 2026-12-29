import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, within } from "@testing-library/react";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import Conversation from "./Conversation";
import type { ConversationItem } from "../session/public";

const here = dirname(fileURLToPath(import.meta.url));
const stylesSource = readOrderedStylesSource(join(here, "../../.."));
const user = (id: string, text: string): ConversationItem => ({ kind: "prose", id, role: "user", text });
const agent = (id: string, text: string): ConversationItem => ({ kind: "prose", id, role: "agent", text });
const readTool = (id: string, status: "in_progress" | "completed", locations: string[] = []): ConversationItem => ({
  kind: "tool",
  id,
  call: { callId: "c1", title: "Read", kind: "read", status, locations, content: [] },
});

beforeEach(() => vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: true })));
afterEach(() => vi.unstubAllGlobals());

describe("Conversation — assistant response reveal", () => {
  it("reveals, holds back, and settles live assistant prose", () => {
    const { unmount: u1 } = render(
      <Conversation items={[user("u1", "Explain it"), agent("a1", "The port is read once at startup.\n\nIt is then han")]} busy />,
    );
    let message = screen.getByTestId("session-message-agent");
    expect(message).toHaveTextContent("The port is read once at startup.");
    expect(message).not.toHaveTextContent("It is then han");
    u1();
    for (const [text, parts] of [["Still **strea", ["Still", "strea"]], ["Half a sen", ["Half", "sen"]]] as const) {
      const { unmount } = render(<Conversation items={[user("u1", "Explain it"), agent("a1", text)]} busy />);
      message = screen.getByTestId("session-message-agent");
      expect(screen.getByTestId("session-reply-pending")).toBeInTheDocument();
      for (const part of parts) expect(message).not.toHaveTextContent(part);
      unmount();
    }
    const { unmount: uDone } = render(
      <Conversation items={[user("u1", "Explain it"), agent("a1", "Done:\n\n- item")]} busy={false} />,
    );
    message = screen.getByTestId("session-message-agent");
    expect(message).not.toHaveAttribute("data-live");
    expect(screen.getByRole("listitem")).toHaveTextContent("item");
    uDone();
    const { unmount: u2 } = render(
      <Conversation items={[user("u1", "Show me"), agent("a1", "Here:\n\n```sh\ncargo test\n\nnpm run web:test")]} busy />,
    );
    message = screen.getByTestId("session-message-agent");
    expect(message).toHaveTextContent("Here:");
    expect(message).not.toHaveTextContent("cargo test");
    u2();
    const { unmount: u3 } = render(
      <Conversation
        items={[user("u1", "Fix login"), agent("a1", "Let me look at the handler."), readTool("x1", "in_progress")]}
        busy
      />,
    );
    expect(screen.getByTestId("session-message-agent")).toHaveTextContent("Let me look at the handler.");
    u3();
    const { unmount: u4 } = render(
      <Conversation
        items={[user("u1", "Go"), agent("a1", "Starting the work now."), readTool("x1", "in_progress")]}
        busy
      />,
    );
    message = screen.getByTestId("session-message-agent");
    expect(message).not.toHaveAttribute("data-live");
    expect(message).toHaveTextContent("Starting the work now.");
    u4();
    const { unmount: u5 } = render(
      <Conversation
        items={[
          user("u1", "Go"),
          agent("a1", "I need your approval."),
          { kind: "permission", id: "q1", requestId: "r1", title: "Run tests", resolved: false },
        ]}
        busy
      />,
    );
    message = screen.getByTestId("session-message-agent");
    expect(message).not.toHaveAttribute("data-live");
    expect(message).toHaveTextContent("I need your approval.");
    u5();
    render(
      <Conversation
        items={[user("u1", "First"), agent("a1", "First answer, whole and unbroken."), user("u2", "Second"), agent("a2", "Partial second")]}
        busy
      />,
    );
    const messages = screen.getAllByTestId("session-message-agent");
    expect(messages).toHaveLength(2);
    expect(messages[0]).toHaveTextContent("First answer, whole and unbroken.");
    expect(messages[1]).toHaveTextContent("");
    expect(within(messages[1]).getByTestId("session-reply-pending")).toBeInTheDocument();
    expect(messages[1]).not.toHaveTextContent("Partial");
  });
});

describe("Conversation — transcript, activity, prompts, and history", () => {
  it("orders transcript work, #1180 live tool gating, pending prompts, and history notes", () => {
    const { unmount: u0 } = render(
      <Conversation
        items={[user("u1", "Go"), agent("a1", "Starting."), readTool("x1", "completed"), agent("a2", "Done with tool.")]}
        busy={false}
      />,
    );
    const turn = screen.getByTestId("session-turn");
    const agents = within(turn).getAllByTestId("session-message-agent");
    const work = within(turn).getByTestId("session-turn-work");
    expect(agents).toHaveLength(2);
    expect(agents[0].compareDocumentPosition(work) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(work.compareDocumentPosition(agents[1]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByText("Starting.")).toBeInTheDocument();
    expect(screen.getByText("Done with tool.")).toBeInTheDocument();
    u0();
    const { unmount: uLive } = render(
      <Conversation
        items={[
          user("u1", "Fix it"),
          readTool("t1", "completed", ["/repo/a.ts"]),
          { kind: "tool", id: "t2", call: { callId: "c2", title: "cargo test", kind: "execute", status: "in_progress", locations: [], content: [] } },
          agent("a1", "Running tests now."),
        ]}
        busy
      />,
    );
    const liveWork = screen.getByTestId("session-turn-work");
    expect(liveWork).toHaveAttribute("data-live", "true");
    expect(liveWork).toHaveAttribute("data-expanded", "false");
    expect(screen.getByTestId("session-turn-work-summary")).toHaveTextContent("Read 1 file · ran 1 command");
    expect(screen.queryByTestId("session-tool-card")).not.toBeInTheDocument();
    uLive();
    const { unmount: uPending } = render(
      <Conversation
        items={[{ ...user("u1", "Ship it"), clientMessageId: "c1", pending: true }, user("u2", "Already delivered")]}
        busy
      />,
    );
    const turns = screen.getAllByTestId("session-message-user");
    expect(turns[0]).toHaveAttribute("data-pending", "true");
    expect(within(turns[0]).getByText("Sending…")).toBeInTheDocument();
    expect(turns[1]).not.toHaveAttribute("data-pending");
    expect(within(turns[1]).queryByText("Sending…")).not.toBeInTheDocument();
    uPending();
    const { unmount: u1 } = render(
      <Conversation
        items={[user("u1", "Clean up"), { kind: "permission", id: "q1", requestId: "r1", title: "Run `rm -rf target/debug`", resolved: false }]}
        busy={false}
      />,
    );
    expect(screen.getByTestId("session-permission-marker")).toHaveAttribute("data-resolved", "false");
    expect(screen.getByText("Permission requested")).toHaveClass("session-note-label");
    expect(screen.getByText("Run rm -rf target/debug")).toHaveClass("session-note-text");
    expect(stylesSource).toMatch(/\.session-note-label\s*\{[^}]*text-transform:\s*uppercase/);
    expect(stylesSource.match(/\.session-note-text\s*\{([^}]*)\}/)?.[1] ?? "").not.toMatch(/text-transform/);
    expect(screen.queryByRole("button", { name: /approve/i })).not.toBeInTheDocument();
    u1();
    const { unmount: u2 } = render(
      <Conversation
        items={[user("u1", "Clean up"), { kind: "permission", id: "q1", requestId: "r1", title: "Run tests?", resolved: true }]}
        busy={false}
      />,
    );
    expect(screen.queryByTestId("session-permission-marker")).not.toBeInTheDocument();
    u2();
    render(
      <Conversation
        items={[
          user("u1", "Switch harness"),
          { kind: "note", id: "n1", tone: "error", text: "The agent stopped." },
          { kind: "note", id: "n2", tone: "info", text: "Client switched harness. Context reset." },
        ]}
        busy={false}
      />,
    );
    expect(screen.getByTestId("session-note-error")).toHaveTextContent("The agent stopped.");
    expect(screen.getByTestId("session-note-info")).toHaveClass("session-divider");
  });
  it("gives every message and work group a stable, unique row id", () => {
    const collectRows = () => [
      screen.getByTestId("session-message-user"),
      screen.getByTestId("session-turn-work"),
      ...screen.getAllByTestId("session-message-agent"),
    ];
    const { rerender } = render(
      <Conversation items={[user("u1", "Go"), readTool("x1", "completed"), agent("a1", "Done.")]} busy={false} />,
    );
    const firstRows = collectRows();
    expect(firstRows).toHaveLength(3);
    expect(firstRows.map((row) => row.getAttribute("data-row-id"))).toEqual(["u1", "work:x1", "a1"]);
    expect(firstRows[0].compareDocumentPosition(firstRows[1]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(firstRows[1].compareDocumentPosition(firstRows[2]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    rerender(
      <Conversation
        items={[user("u1", "Go"), readTool("x1", "completed"), agent("a1", "Done."), agent("a2", "More.")]}
        busy={false}
      />,
    );
    const nextRows = collectRows();
    expect(nextRows).toHaveLength(4);
    expect(nextRows[0]).toBe(firstRows[0]);
    expect(nextRows[1]).toBe(firstRows[1]);
    expect(nextRows[2]).toBe(firstRows[2]);
    expect(nextRows[3]).toHaveAttribute("data-row-id", "a2");
  });
});