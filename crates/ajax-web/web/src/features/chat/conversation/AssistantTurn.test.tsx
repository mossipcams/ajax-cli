import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import AssistantTurn from "./AssistantTurn";
import TranscriptRow from "./Turn";
import type { ConversationItem } from "../session/public";

const agentProse = (text: string): ConversationItem => ({ kind: "prose", id: "a1", role: "agent", text });

describe("AssistantTurn — live pending indicator", () => {
  it("shows, updates, and omits the pending indicator across live states", () => {
    const { unmount: u1 } = render(<AssistantTurn item={agentProse("Still **strea")} live />);
    expect(screen.getByTestId("session-reply-pending")).toBeInTheDocument();
    expect(screen.getByTestId("session-reply-pending")).toHaveAttribute("aria-hidden", "true");
    const message = screen.getByTestId("session-message-agent");
    expect(message).not.toHaveTextContent("Still");
    expect(message).not.toHaveTextContent("strea");
    u1();
    const { unmount: u2 } = render(<AssistantTurn item={agentProse("First paragraph.\n\nSecond partial")} live />);
    expect(screen.getByTestId("session-reply-pending")).toBeInTheDocument();
    expect(screen.getByText("First paragraph.")).toBeInTheDocument();
    expect(screen.queryByText(/Second partial/)).not.toBeInTheDocument();
    u2();
    render(<AssistantTurn item={agentProse("Done:\n\n- item")} live={false} />);
    expect(screen.queryByTestId("session-reply-pending")).not.toBeInTheDocument();
  });
});

describe("AssistantTurn — copy control", () => {
  beforeEach(() => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn().mockResolvedValue(undefined) } });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("shows, hides, copies, and handles clipboard rejection on settled rows", async () => {
    const { unmount: u1 } = render(<TranscriptRow item={agentProse("Done:\n\n- item")} live={false} handle="test" />);
    expect(screen.getByRole("button", { name: "Copy answer" })).toBeInTheDocument();
    u1();
    const { unmount: u2 } = render(<TranscriptRow item={agentProse("Half a sen")} live handle="test" />);
    expect(screen.queryByRole("button", { name: /copy/i })).not.toBeInTheDocument();
    u2();
    const source = "Done:\n\n- **item**";
    const { unmount: u3 } = render(<TranscriptRow item={agentProse(source)} live={false} handle="test" />);
    fireEvent.click(screen.getByRole("button", { name: "Copy answer" }));
    await waitFor(() => {
      expect(navigator.clipboard.writeText).toHaveBeenCalledWith(source);
    });
    expect(screen.getByRole("button", { name: "Copied" })).toHaveAttribute("data-copied", "true");
    u3();
    vi.mocked(navigator.clipboard.writeText).mockRejectedValue(new DOMException("denied"));
    render(<TranscriptRow item={agentProse("Settled answer.")} live={false} handle="test" />);
    expect(() => fireEvent.click(screen.getByRole("button", { name: "Copy answer" }))).not.toThrow();
    await waitFor(() => {
      expect(navigator.clipboard.writeText).toHaveBeenCalledWith("Settled answer.");
    });
    expect(screen.getByRole("button", { name: "Copy answer" })).toHaveAttribute("data-copied", "false");
  });
});

describe("Conversation — copy control placement", () => {
  it("does not add a copy control to operator messages", async () => {
    const { default: UserTurn } = await import("./UserTurn");
    render(<UserTurn item={{ kind: "prose", id: "u1", role: "user", text: "Explain it" }} />);
    expect(screen.queryByRole("button", { name: /copy/i })).not.toBeInTheDocument();
  });
});