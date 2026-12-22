import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import Conversation from "./Conversation";
import { formatMessageTime } from "./MessageTime";
import type { ConversationItem } from "../session/public";

describe("formatMessageTime", () => {
  it("renders Chicago time, zone label, and cross-day dates", () => {
    const winter = Date.UTC(2026, 0, 15, 18, 5);
    expect(formatMessageTime(winter, winter)).toBe("12:05 PM CST");
    const summer = Date.UTC(2026, 6, 15, 18, 5);
    expect(formatMessageTime(summer, summer)).toBe("1:05 PM CDT");
    expect(formatMessageTime(winter, winter + 86_400_000)).toBe("Jan 15, 12:05 PM CST");
  });
});

describe("MessageTime", () => {
  it("uses the server timestamp instead of stamping on first render", () => {
    const serverAt = Date.UTC(2026, 0, 15, 18, 5);
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(Date.UTC(2026, 5, 1, 12, 0));
    const items = [
      { kind: "prose" as const, id: "i-server", role: "agent" as const, text: "Hi", atMs: serverAt },
    ];
    render(<Conversation items={items} busy={false} handle="t1" />);
    const time = screen.getByTestId("session-message-time");
    expect(time).toHaveAttribute("dateTime", new Date(serverAt).toISOString());
    expect(time).toHaveTextContent(formatMessageTime(serverAt, Date.UTC(2026, 5, 1, 12, 0)));
    expect(localStorage.getItem("ajax.web.chat.times.t1")).toBeNull();
    nowSpy.mockRestore();
  });
});

describe("Conversation timestamps", () => {
  it("shows one time under each prompt and response, outside the message text", () => {
    localStorage.clear();
    const items: ConversationItem[] = [
      { kind: "prose", id: "i1", role: "user", text: "Question" },
      { kind: "prose", id: "i2", role: "agent", text: "Answer" },
    ];
    render(<Conversation items={items} busy={false} handle="t1" />);
    expect(screen.getAllByTestId("session-message-time")).toHaveLength(2);
    expect(screen.getByTestId("session-message-user")).toHaveTextContent(/^Question$/);
  });
});