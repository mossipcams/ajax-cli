import { describe, it, expect } from "vitest";
import { render, fireEvent, screen } from "@testing-library/react";
import ToolCard from "./ToolCard";
import { CONTENT_PREVIEW_LINES } from "./presentation";
import type { ToolCall } from "../session/public";

const call = (overrides: Partial<ToolCall> = {}): ToolCall => ({
  callId: "c1",
  title: "Read File",
  kind: "read",
  status: "completed",
  locations: ["/repo/crates/gateway/src/serve.rs"],
  content: [],
  ...overrides,
});

describe("ToolCard", () => {
  it("labels read and edit rows verb-first with the filename", () => {
    const path = "/repo/crates/gateway/src/serve.rs";
    const { unmount } = render(<ToolCard call={call({ kind: "read", locations: [path] })} />);
    expect(screen.getByRole("button", { name: /Read serve\.rs/i })).toBeInTheDocument();
    unmount();
    render(<ToolCard call={call({ kind: "edit", title: "Edit File", locations: [path] })} />);
    expect(screen.getByRole("button", { name: /Edited serve\.rs/i })).toBeInTheDocument();
  });

  it("does not auto-expand a completed read even with long content", () => {
    const lines = Array.from({ length: CONTENT_PREVIEW_LINES + 4 }, (_, i) => `line ${i + 1}`).join("\n");
    render(<ToolCard call={call({ content: [{ type: "text", text: lines }] })} />);
    expect(screen.getByRole("button", { name: /Read serve\.rs/i })).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByTestId("session-tool-output")).not.toBeInTheDocument();
  });

  it("auto-expands a failed call and previews the tail of long output", () => {
    const head = Array.from({ length: 10 }, (_, i) => `setup ${i}`).join("\n");
    const tail = "assertion `left == right` failed\n  left: 1\n  right: 2";
    render(
      <ToolCard
        call={call({
          kind: "execute",
          title: "cargo nextest",
          status: "failed",
          locations: [],
          content: [{ type: "text", text: `${head}\n${tail}` }],
        })}
      />,
    );
    const output = screen.getByTestId("session-tool-output");
    expect(output).toBeInTheDocument();
    expect(output).toHaveTextContent("assertion");
    expect(output).not.toHaveTextContent("setup 0");
    expect(screen.getByTestId("session-tool-output-expand")).toHaveTextContent("5 more lines");
    expect(screen.getByTestId("session-tool-failure-body")).toBeInTheDocument();
    expect(output).toHaveAttribute("data-block-kind", "output");
  });

  it.each([
    { kind: "search" as const, expected: "search" },
    { kind: "read" as const, expected: "read" },
  ])("tags $kind output blocks by tool kind", ({ kind, expected }) => {
    const content = [{ type: "text" as const, text: kind === "search" ? "src/main.rs\nsrc/lib.rs" : "fn main() {}" }];
    render(<ToolCard call={call({ kind, status: "in_progress", content })} />);
    expect(screen.getByTestId("session-tool-output")).toHaveAttribute("data-block-kind", expected);
  });

  it("renders image and resource_link blocks in tool output", () => {
    render(
      <ToolCard
        call={call({
          status: "in_progress",
          content: [
            { type: "image", mimeType: "image/png", data: "aGVsbG8=" },
            { type: "resource_link", name: "README.md", uri: "file:///README.md" },
          ],
        })}
      />,
    );
    expect(screen.getByTestId("session-output-image")).toBeInTheDocument();
    expect(screen.getByTestId("session-output-resource-link")).toHaveTextContent("README.md");
  });

  it("auto-expands a completed call that returned an image", () => {
    render(
      <ToolCard
        call={call({
          kind: "other",
          title: "Screenshot",
          status: "completed",
          locations: [],
          content: [{ type: "image", mimeType: "image/png", data: "aGVsbG8=" }],
        })}
      />,
    );
    expect(screen.getByRole("button", { name: /Screenshot/i })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByTestId("session-output-image")).toBeInTheDocument();
  });

  it("#1707: keeps an auto-opened body expanded when the call completes", () => {
    const running = call({
      kind: "execute",
      title: "cargo test",
      status: "in_progress",
      locations: [],
      content: [{ type: "text", text: "running output" }],
    });
    const { rerender } = render(<ToolCard call={running} />);
    const btn = () => screen.getByRole("button", { name: /cargo test/i });
    expect(btn()).toHaveAttribute("aria-expanded", "true");
    rerender(<ToolCard call={{ ...running, status: "completed" }} />);
    expect(btn()).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByTestId("session-tool-output")).toBeInTheDocument();
  });

  it("previews the head for non-failed output and expands on demand", () => {
    const lines = Array.from({ length: CONTENT_PREVIEW_LINES + 3 }, (_, i) => `line ${i + 1}`).join("\n");
    render(
      <ToolCard
        call={call({
          kind: "execute",
          title: "cargo test",
          status: "in_progress",
          locations: [],
          content: [{ type: "text", text: lines }],
        })}
      />,
    );
    const output = screen.getByTestId("session-tool-output");
    expect(output).toHaveTextContent("line 1");
    expect(output).not.toHaveTextContent(`line ${CONTENT_PREVIEW_LINES + 3}`);
    fireEvent.click(screen.getByTestId("session-tool-output-expand"));
    expect(output).toHaveTextContent(`line ${CONTENT_PREVIEW_LINES + 3}`);
  });
});