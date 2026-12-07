import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, screen } from "@testing-library/react";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";
import { Conversation } from "../conversation/public";
import { thoughtSnippet, type ConversationItem, type ToolCall } from "../session/public";

const stylesSource = readOrderedStylesSource(join(dirname(fileURLToPath(import.meta.url)), "../../.."));
beforeEach(() => vi.stubGlobal("matchMedia", vi.fn().mockReturnValue({ matches: true })));
afterEach(() => vi.unstubAllGlobals());

const user = (id: string, text: string): ConversationItem => ({ kind: "prose", id, role: "user", text });
const agent = (id: string, text: string): ConversationItem => ({ kind: "prose", id, role: "agent", text });
const call = (o: Partial<ToolCall> = {}): ToolCall => ({ callId: "c1", title: "Edit config", kind: "edit", status: "completed", locations: ["/repo/src/config.ts"], content: [], ...o });
const tool = (id: string, o: Partial<ToolCall> = {}): ConversationItem => ({ kind: "tool", id, call: call({ callId: id, ...o }) });
const expand = () => fireEvent.click(screen.getByTestId("session-turn-work-summary"));
const work = () => screen.getByTestId("session-turn-work");

function busyReadExecute(withAgent: boolean) {
  const items: ConversationItem[] = [user("u1", "Fix it"), tool("e1", { kind: "read", status: "completed", locations: [withAgent ? "/repo/a.ts" : "/repo/src/config.ts"] }), tool("e2", { kind: "execute", title: "cargo test", status: "in_progress", locations: [] })];
  if (withAgent) items.push(agent("a1", "Running tests now."));
  return items;
}

function cargoTurn(status: ToolCall["status"], withAnswer = false) {
  const items: ConversationItem[] = [user("u1", "Run tests"), tool("e1", { kind: "execute", title: "cargo test", status, locations: [], content: [{ type: "text", text: "running output" }] })];
  if (withAnswer) items.push(agent("a1", "Done."));
  return items;
}

const conversation = (items: ConversationItem[], busy = false) => render(<Conversation items={items} busy={busy} />);

describe("ActivityDisclosure", () => {
  it("keeps thoughts, plans, and tool rows behind the disclosure when collapsed", () => {
    conversation([user("u1", "Fix it"), { kind: "thought", id: "t1", text: "Checking the router" }, tool("e1", { kind: "read", status: "completed" }), { kind: "plan", id: "p1", entries: [{ content: "Patch", status: "in_progress" }] }, agent("a1", "Fixed.")]);
    expect(screen.getAllByTestId("session-turn-work-summary")).toHaveLength(1);
    expect(screen.queryByTestId("session-tool-card")).not.toBeInTheDocument();
    expect(screen.queryByTestId("session-thinking")).not.toBeInTheDocument();
    expect(screen.queryByTestId("session-plan")).not.toBeInTheDocument();
    expect(screen.getByTestId("session-message-agent")).toHaveTextContent("Fixed.");
  });

  it.each([
    {
      name: "#1180: hides in-flight tool rows when agent prose follows work on a busy turn",
      items: busyReadExecute(true),
      extra: () => expect(work()).toHaveAttribute("data-live", "true"),
    },
    {
      name: "#1180: shows the counted summary without tool rows while the turn runs",
      items: busyReadExecute(false),
      extra: () => {
        expect(screen.getByTestId("session-turn-work-summary")).not.toHaveTextContent("Running cargo test");
        expect(screen.queryByTestId("session-tool-output")).not.toBeInTheDocument();
      },
    },
  ])("$name", ({ items, extra }) => {
    conversation(items, true);
    expect(screen.getByTestId("session-turn-work-summary")).toHaveTextContent("Read 1 file · ran 1 command");
    expect(screen.queryByTestId("session-tool-card")).not.toBeInTheDocument();
    extra();
  });

  it("falls back to the live plan step, then reasoning, with no call in flight", () => {
    const { unmount } = conversation([user("u1", "Fix it"), { kind: "plan", id: "p1", entries: [{ content: "Patch the listener", status: "in_progress" }] }], true);
    expect(screen.getByTestId("session-turn-work-summary")).toHaveTextContent("Patch the listener…");
    unmount();
    conversation([user("u1", "Fix it"), { kind: "thought", id: "t1", text: "Checking auth" }], true);
    expect(screen.getByTestId("session-turn-work-summary")).toHaveTextContent("Checking auth");
  });

  it("collapses to a counted summary when the turn finishes", () => {
    conversation([user("u1", "Fix it"), tool("r1", { kind: "read", startedAt: 1_000, endedAt: 2_000 }), tool("r2", { kind: "read" }), tool("x1", { kind: "edit" }), tool("x2", { kind: "edit" }), tool("s1", { kind: "execute", startedAt: 3_000, endedAt: 39_000 }), agent("a1", "Done.")]);
    expect(screen.getByTestId("session-turn-work-summary")).toHaveTextContent("Read 2 files · edited 2 files · ran 1 command · 38s");
  });

  it("opens the full timeline on tap and keeps that choice as the turn grows", () => {
    const items: ConversationItem[] = [user("u1", "Fix it"), { kind: "thought", id: "t1", text: "Checking the router" }, tool("e1", { content: [{ type: "text", text: "ok" }] })];
    const view = conversation(items);
    expect(screen.queryByTestId("session-tool-card")).not.toBeInTheDocument();
    expand();
    expect(work()).toHaveAttribute("data-expanded", "true");
    expect(screen.getByTestId("session-thinking")).toBeInTheDocument();
    view.rerender(<Conversation items={[...items, tool("e2")]} busy={false} />);
    expect(work()).toHaveAttribute("data-expanded", "true");
    expand();
    expect(work()).toHaveAttribute("data-expanded", "false");
  });

  it("keeps a manual collapse shut even when a later call fails", () => {
    const items = [user("u1", "Fix it"), tool("e1")];
    const view = conversation(items);
    expand();
    expand();
    view.rerender(<Conversation items={[...items, tool("e2", { status: "failed" })]} busy={false} />);
    expect(work()).toHaveAttribute("data-expanded", "false");
  });

  it("opens itself on a failure, with the failing output already visible", () => {
    conversation([user("u1", "Try again"), tool("e1", { status: "failed", content: [{ type: "text", text: "exit 1" }] })]);
    expect(work()).toHaveAttribute("data-expanded", "true");
    expect(work()).toHaveClass("has-failure");
    expect(screen.getByTestId("session-turn-work-summary")).toHaveTextContent("1 failed");
    expect(screen.getByTestId("session-tool-output")).toHaveTextContent("exit 1");
  });

  it("opens itself while the turn waits on an approval", () => {
    conversation([user("u1", "Ship it"), tool("e1"), { kind: "permission", id: "q1", requestId: "7", title: "Run tests?", resolved: false }], true);
    expect(work()).toHaveAttribute("data-expanded", "true");
  });

  it("#1612 stays open after the approval is answered", () => {
    const pending: ConversationItem[] = [user("u1", "Ship it"), tool("e1"), { kind: "permission", id: "q1", requestId: "7", title: "Run tests?", resolved: false }];
    const view = conversation(pending, true);
    view.rerender(<Conversation items={pending.map((item) => (item.kind === "permission" ? { ...item, resolved: true } : item))} busy />);
    expect(work()).toHaveAttribute("data-expanded", "true");
  });

  it("keeps tool bodies collapsed until the row is opened", () => {
    conversation([user("u1", "Change the port"), { kind: "tool", id: "e1", call: call({ content: [{ type: "diff", path: "/repo/src/config.ts", oldText: "port = 1\n", newText: "port = 2\n" }] }) }]);
    expand();
    expect(screen.getByTestId("session-tool-card")).toBeInTheDocument();
    expect(screen.queryByTestId("session-tool-diff")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Edited config\.ts/i }));
    const diff = screen.getByTestId("session-tool-diff");
    expect(diff).toHaveTextContent("-port = 1");
    expect(diff).toHaveTextContent("+port = 2");
  });

  it("renders the plan as a checklist inside the timeline", () => {
    conversation([user("u1", "Plan it"), { kind: "plan", id: "p1", entries: [{ content: "Read", status: "completed" }, { content: "Patch", status: "in_progress" }] }]);
    expand();
    const steps = screen.getAllByRole("listitem");
    expect(steps).toHaveLength(2);
    expect(steps[1]).toHaveAttribute("data-status", "in_progress");
  });

  it("keeps reasoning collapsed inside the timeline until it is asked for", () => {
    conversation([user("u1", "Fix it"), { kind: "thought", id: "t1", text: "Checking the router" }]);
    expand();
    expect(screen.queryByTestId("session-thinking-body")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /thinking/i }));
    expect(screen.getByTestId("session-thinking-body")).toHaveTextContent("Checking the router");
  });

  it("renders a collapsed reasoning line as one unbroken run of prose", () => {
    const text = "The port is read in config.ts and again in the listener bootstrap, so both need to move together or the dev server binds twice.";
    conversation([user("u1", "Why?"), { kind: "thought", id: "t1", text }]);
    expand();
    expect(screen.getByText(thoughtSnippet(text, 90))).toBeInTheDocument();
  });

  it.each([
    { rule: /\.session-thinking\s*\{([^}]*)\}/, bad: /font-style/ },
    { rule: /\.session-toolcard-body\s*\{([^}]*)\}/, bad: /padding:[^;]*24px/ },
  ])("style guard $bad", ({ rule, bad }) => {
    expect(stylesSource.match(rule)?.[1] ?? "").not.toMatch(bad);
  });

  it("counts searches in the collapsed summary", () => {
    conversation([user("u1", "Fix it"), tool("s1", { kind: "search", status: "completed", locations: ["auth"] }), agent("a1", "Done.")]);
    expect(screen.getByTestId("session-turn-work-summary")).toHaveTextContent("Searched 1 query");
  });

  it("files an answered permission into the timeline as history", () => {
    conversation([user("u1", "Clean up"), { kind: "permission", id: "q1", requestId: "r1", title: "Run tests?", resolved: true }]);
    expect(screen.queryByTestId("session-permission-marker")).not.toBeInTheDocument();
    expand();
    expect(screen.getByTestId("session-permission-marker")).toHaveAttribute("data-resolved", "true");
  });

  it("#1707: keeps a completed tool body collapsed when it finished while the turn stayed collapsed", () => {
    const view = conversation(cargoTurn("in_progress"), true);
    expect(screen.queryByTestId("session-tool-card")).not.toBeInTheDocument();
    view.rerender(<Conversation items={cargoTurn("completed", true)} busy={false} />);
    expand();
    expect(screen.getByRole("button", { name: /cargo test/i })).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByTestId("session-tool-output")).not.toBeInTheDocument();
  });

  it("#1707: keeps an auto-opened tool body open after turn collapse, completion, and re-expand", () => {
    const view = conversation(cargoTurn("in_progress"), true);
    expand();
    expect(screen.getByRole("button", { name: /cargo test/i })).toHaveAttribute("aria-expanded", "true");
    expand();
    expect(screen.queryByTestId("session-tool-card")).not.toBeInTheDocument();
    view.rerender(<Conversation items={cargoTurn("completed", true)} busy={false} />);
    expand();
    expect(screen.getByRole("button", { name: /cargo test/i })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByTestId("session-tool-output")).toHaveTextContent("running output");
  });
});

describe("ActivityDisclosure — #1706 independence", () => {
  const twoTurns = () => [user("u1", "First"), tool("t1"), agent("a1", "Done."), user("u2", "Second"), tool("t2")];

  it.each([
    {
      name: "#1706: expanding one turn leaves the others collapsed",
      steps: (s: HTMLElement[]) => [() => fireEvent.click(s[0])],
      expected: ["true", "false"] as const,
    },
    {
      name: "#1706: collapsing one turn leaves an expanded other open",
      steps: (s: HTMLElement[]) => [() => fireEvent.click(s[0]), () => fireEvent.click(s[1]), () => fireEvent.click(s[0])],
      expected: ["false", "true"] as const,
    },
  ])("$name", ({ steps, expected }) => {
    conversation(twoTurns());
    const summaries = screen.getAllByTestId("session-turn-work-summary");
    expect(screen.getAllByTestId("session-turn-work")).toHaveLength(2);
    for (const step of steps(summaries)) step();
    const after = screen.getAllByTestId("session-turn-work");
    expect(after[0]).toHaveAttribute("data-expanded", expected[0]);
    expect(after[1]).toHaveAttribute("data-expanded", expected[1]);
  });
});