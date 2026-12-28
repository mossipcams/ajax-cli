import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import type { ReactNode } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import LiveHead from "./LiveHead";
import { buildHeadView, headState, isTaskLevelAttention } from "./headView";
import { initialHeadViewForTests } from "./headView.testHelpers";
import { parseServerFrame } from "../session/transport/parse";
import { projectWireEvent } from "../session/projectWireInput";
import type { ChatSessionView } from "../session/public";
import { initialChatSessionReducerState, reduceChatSession } from "../session/reducer";

const noop = vi.fn();

function mountHead(
  viewOverrides: Parameters<typeof initialHeadViewForTests>[0] = {},
  extra?: { actions?: ReactNode; permission?: ReactNode },
) {
  const view = initialHeadViewForTests(viewOverrides);
  return render(
    <LiveHead
      view={view}
      permission={extra?.permission ?? null}
      actions={extra?.actions}
      onStop={noop}
    />,
  );
}

describe("headState precedence", () => {
  it("maps session busy to working", () => {
    expect(headState(null, null, true, null)).toBe("working");
  });

  it("does not derive state from raw ACP status", () => {
    expect(headState(null, null, false, null)).toBe("idle");
  });

});

describe("isTaskLevelAttention", () => {
  it("is true for task waiting or error without an ACP decision", () => {
    expect(isTaskLevelAttention("attention", { status: "waiting" }, null)).toBe(true);
    expect(isTaskLevelAttention("attention", { status: "error" }, null)).toBe(true);
  });

  it("is false when an ACP decision or non-attention state owns the head", () => {
    expect(
      isTaskLevelAttention(
        "attention",
        { status: "waiting" },
        { requestId: "1", title: "Run?", detail: "" },
      ),
    ).toBe(false);
    expect(isTaskLevelAttention("working", { status: "waiting" }, null)).toBe(false);
  });
});

describe("LiveHead task attention chrome", () => {
  it("shows one explanation line without duplicating the needs-you label", () => {
    mountHead(
      {
        state: "attention",
        tone: "waiting",
        taskAttention: { status: "waiting", explanation: "Waiting for review" },
        attentionText: "Waiting for review",
        showHeadLine: false,
      },
      { actions: <button type="button">Review</button> },
    );
    expect(screen.queryByText("Needs you")).not.toBeInTheDocument();
    expect(screen.getByTestId("session-attention")).toHaveTextContent("Waiting for review");
    expect(screen.getByRole("button", { name: "Review" })).toBeInTheDocument();
  });
});

describe("LiveHead idle actions (#1888)", () => {
  it("shows the given actions on an idle connected head", () => {
    mountHead({ state: "idle", connected: true }, { actions: <button type="button">Create PR</button> });
    expect(screen.getByRole("button", { name: "Create PR" })).toBeInTheDocument();
  });

  it("hides idle actions while disconnected", () => {
    mountHead({ state: "idle", connected: false }, { actions: <button type="button">Create PR</button> });
    expect(screen.queryByRole("button", { name: "Create PR" })).not.toBeInTheDocument();
  });

  it("does not show actions on a working head", () => {
    mountHead({ state: "working", tone: "running", connected: true }, { actions: <button type="button">Create PR</button> });
    expect(screen.queryByRole("button", { name: "Create PR" })).not.toBeInTheDocument();
  });
});

describe("LiveHead connection badge", () => {
  it("shows one badge: a dropped socket replaces the state label", () => {
    mountHead({ state: "idle", connected: false });

    expect(screen.getByTestId("session-head-offline")).toHaveTextContent("Reconnecting");
    expect(screen.queryByText("Ready")).not.toBeInTheDocument();
  });

  it("shows Can't start instead of Reconnecting when the session failed to start (#1633)", () => {
    mountHead({ state: "idle", connected: false, failed: true });

    expect(screen.getByTestId("session-head-offline")).toHaveTextContent("Can't start");
    expect(screen.getByTestId("session-head-offline")).not.toHaveTextContent("Reconnecting");
  });

  it("shows the state label while connected", () => {
    mountHead({ state: "idle", connected: true });

    expect(screen.getByText("Ready")).toBeInTheDocument();
    expect(screen.queryByTestId("session-head-offline")).not.toBeInTheDocument();
  });
});

describe("LiveHead context usage", () => {
  it("parses usage_reset without payload fields", () => {
    expect(parseServerFrame(JSON.stringify({
      type: "event", protocolVersion: 2, cursor: 7,
      payload: { type: "usage_reset" },
    }))).toEqual({ kind: "event", cursor: 7, event: { type: "usage_reset" } });
  });

  it("clears context usage through the wire projection until new usage arrives", () => {
    let state = reduceChatSession(initialChatSessionReducerState, { type: "prompt", text: "hello" });
    const applyWire = (payload: object) => {
      const frame = parseServerFrame(JSON.stringify({
        type: "event", protocolVersion: 2, cursor: 7, payload,
      }));
      if (!frame || frame.kind !== "event") throw new Error("expected event frame");
      const event = projectWireEvent(frame.event);
      if (!event) throw new Error("expected projected event");
      state = reduceChatSession(state, { type: "event", event });
    };
    const headView = () => buildHeadView({
      session: state.view, taskAttention: null, hasActivity: false,
      activityAgeMs: 0, connected: true,
    });

    applyWire({ type: "usage", used: 90, size: 100 });
    expect(state.view.usage).toEqual({ context: { used: 90, size: 100 } });
    const { rerender } = render(<LiveHead view={headView()} permission={null} onStop={noop} />);
    expect(screen.getByTestId("session-usage")).toHaveTextContent("Context 90% full");
    const beforeReset = state;

    applyWire({ type: "usage_reset" });
    expect(state.view.usage).toEqual({ context: null });
    expect(state.view.conversation).toBe(beforeReset.view.conversation);
    expect(state.view.turn).toBe(beforeReset.view.turn);
    rerender(<LiveHead view={headView()} permission={null} onStop={noop} />);
    expect(screen.queryByTestId("session-usage")).not.toBeInTheDocument();

    applyWire({ type: "usage", used: 5, size: 100 });
    expect(state.view.usage).toEqual({ context: { used: 5, size: 100 } });
    rerender(<LiveHead view={headView()} permission={null} onStop={noop} />);
    expect(screen.getByTestId("session-usage")).toHaveTextContent("Context 5% full");
  });

  it.each([true, false])("places usage once beside the label when connected=%s", (connected) => {
    mountHead({ connected, showHeadLine: true, usage: { used: 25, size: 100 } });
    const meter = screen.getByTestId("session-usage");
    const label = screen.getByText(connected ? "Ready" : "Reconnecting");
    const headLine = screen.getByTestId("session-head-line");
    expect(headLine).toContainElement(label);
    expect(headLine).toContainElement(meter);
    expect(headLine).toHaveTextContent(
      `${connected ? "Ready" : "Reconnecting"}Context 25% full`,
    );
    expect(screen.getAllByTestId("session-usage")).toHaveLength(1);
  });

  it("keeps usage once at the bottom when task attention hides the head line", () => {
    mountHead({
      state: "attention",
      showHeadLine: false,
      taskAttention: { status: "waiting" },
      attentionText: "Waiting for review",
      usage: { used: 25, size: 100 },
    });
    expect(screen.queryByTestId("session-head-line")).toBeNull();
    const section = screen.getByTestId("session-head");
    const usage = screen.getByTestId("session-usage");
    expect(section).toContainElement(usage);
    expect(section).toHaveTextContent("Waiting for reviewContext 25% full");
    expect(screen.getAllByTestId("session-usage")).toHaveLength(1);
  });

  it("shows reported usage in idle below 70%", () => {
    mountHead({ state: "idle", usage: { used: 25, size: 100 } });
    expect(screen.getByTestId("session-usage")).toHaveTextContent("Context 25% full");
  });

  it("shows reported usage while working below 70%", () => {
    mountHead({
      state: "working",
      tone: "running",
      usage: { used: 40, size: 100 },
      hasActivity: true,
    });
    expect(screen.getByTestId("session-usage")).toHaveTextContent("Context 40% full");
  });

  it("does not render a meter when usage is absent", () => {
    mountHead({ state: "idle", usage: null });
    expect(screen.queryByTestId("session-usage")).not.toBeInTheDocument();
  });

  it("warns when context pressure is at or above 90%", () => {
    mountHead({ state: "idle", usage: { used: 92, size: 100 } });
    expect(screen.getByTestId("session-usage")).toHaveClass("is-tight");
  });
});

describe("LiveHead stop control (#1709)", () => {
  it("shows Stopping… and disables Stop immediately after tap", () => {
    const onStop = vi.fn();
    render(
      <LiveHead
        view={initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true })}
        permission={null}
        onStop={onStop}
      />,
    );
    const stop = screen.getByTestId("session-cancel");
    expect(stop).toHaveTextContent("Stop");
    expect(stop).toBeEnabled();
    fireEvent.click(stop);
    expect(stop).toHaveTextContent("Stopping…");
    expect(stop).toBeDisabled();
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith(true);
  });

  it("calls onStop only once when Stop is tapped repeatedly", () => {
    const onStop = vi.fn();
    render(
      <LiveHead
        view={initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true })}
        permission={null}
        onStop={onStop}
      />,
    );
    const stop = screen.getByTestId("session-cancel");
    fireEvent.click(stop);
    fireEvent.click(stop);
    fireEvent.click(stop);
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it("returns Stop to enabled when the view leaves working", () => {
    const onStop = vi.fn();
    const working = initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true });
    const { rerender } = render(<LiveHead view={working} permission={null} onStop={onStop} />);
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(screen.getByTestId("session-cancel")).toHaveTextContent("Stopping…");

    rerender(<LiveHead view={initialHeadViewForTests({ state: "idle" })} permission={null} onStop={onStop} />);
    expect(screen.queryByTestId("session-cancel")).not.toBeInTheDocument();

    rerender(<LiveHead view={working} permission={null} onStop={onStop} />);
    const stop = screen.getByTestId("session-cancel");
    expect(stop).toHaveTextContent("Stop");
    expect(stop).toBeEnabled();
  });

  it("clears pending when the session disconnects", () => {
    const onStop = vi.fn();
    const working = initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true, connected: true });
    const { rerender } = render(<LiveHead view={working} permission={null} onStop={onStop} />);
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(screen.getByTestId("session-cancel")).toHaveTextContent("Stopping…");

    rerender(
      <LiveHead
        view={initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true, connected: false })}
        permission={null}
        onStop={onStop}
      />,
    );
    rerender(<LiveHead view={working} permission={null} onStop={onStop} />);
    const stop = screen.getByTestId("session-cancel");
    expect(stop).toHaveTextContent("Stop");
    expect(stop).toBeEnabled();
  });

  it("disables Stop while reconnecting so a tap is never silently dropped", () => {
    const onStop = vi.fn();
    render(
      <LiveHead
        view={initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true, connected: false })}
        permission={null}
        onStop={onStop}
      />,
    );
    const stop = screen.getByTestId("session-cancel");
    expect(stop).toBeDisabled();
    fireEvent.click(stop);
    expect(onStop).not.toHaveBeenCalled();
  });

  it("shows Stopping… while composer stopping prop is true", () => {
    const onStop = vi.fn();
    render(
      <LiveHead
        view={initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true })}
        permission={null}
        onStop={onStop}
        stopping
      />,
    );
    const stop = screen.getByTestId("session-cancel");
    expect(stop).toHaveTextContent("Stopping…");
    expect(stop).toBeDisabled();
    expect(onStop).not.toHaveBeenCalled();
  });

  describe("stop window expiry", () => {
    beforeEach(() => {
      vi.useFakeTimers();
    });

    afterEach(() => {
      vi.useRealTimers();
    });

    it("#1709: re-enables Stop after 5s while still working and allows another cancel", () => {
      const onStop = vi.fn();
      const working = initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true });
      render(<LiveHead view={working} permission={null} onStop={onStop} />);
      const stop = screen.getByTestId("session-cancel");
      fireEvent.click(stop);
      expect(stop).toHaveTextContent("Stopping…");
      expect(stop).toBeDisabled();
      expect(onStop).toHaveBeenCalledTimes(1);

      act(() => {
        vi.advanceTimersByTime(5000);
      });

      expect(stop).toHaveTextContent("Stop");
      expect(stop).toBeEnabled();
      fireEvent.click(stop);
      expect(onStop).toHaveBeenCalledTimes(2);
    });

    it("#1709: re-enables Stop after 5s when composer stopping prop stays true", () => {
      const onStop = vi.fn();
      const working = initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true });
      render(<LiveHead view={working} permission={null} onStop={onStop} stopping />);
      const stop = screen.getByTestId("session-cancel");
      expect(stop).toHaveTextContent("Stopping…");
      expect(stop).toBeDisabled();
      expect(onStop).not.toHaveBeenCalled();

      act(() => {
        vi.advanceTimersByTime(5000);
      });

      expect(stop).toHaveTextContent("Stop");
      expect(stop).toBeEnabled();
      fireEvent.click(stop);
      expect(onStop).toHaveBeenCalledTimes(1);
    });
  });

  it("clears attention Stop pending when streamBusy ends", () => {
    const onStop = vi.fn();
    const attentionBusy = initialHeadViewForTests({
      state: "attention",
      tone: "waiting",
      taskAttention: { status: "waiting" },
      attentionText: "Waiting for review",
      showHeadLine: false,
      streamBusy: true,
    });
    const { rerender } = render(
      <LiveHead view={attentionBusy} permission={null} actions={null} onStop={onStop} />,
    );
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(screen.getByTestId("session-cancel")).toHaveTextContent("Stopping…");

    rerender(
      <LiveHead
        view={initialHeadViewForTests({
          state: "attention",
          tone: "waiting",
          taskAttention: { status: "waiting" },
          attentionText: "Waiting for review",
          showHeadLine: false,
          streamBusy: false,
        })}
        permission={null}
        actions={null}
        onStop={onStop}
      />,
    );
    expect(screen.queryByTestId("session-cancel")).not.toBeInTheDocument();

    rerender(
      <LiveHead view={attentionBusy} permission={null} actions={null} onStop={onStop} />,
    );
    const stop = screen.getByTestId("session-cancel");
    expect(stop).toHaveTextContent("Stop");
    expect(stop).toBeEnabled();
  });
});

describe("LiveHead stop control", () => {
  it("cancels with an explicit keepQueue true, not the click event", () => {
    const onStop = vi.fn();
    render(
      <LiveHead
        view={initialHeadViewForTests({ state: "working", tone: "running", hasActivity: true })}
        permission={null}
        onStop={onStop}
      />,
    );
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith(true);
  });
});

describe("LiveHead attention stop control (#1629)", () => {
  it("offers Stop while a waiting task's turn is running", () => {
    const onStop = vi.fn();
    render(
      <LiveHead
        view={initialHeadViewForTests({
          state: "attention",
          tone: "waiting",
          taskAttention: { status: "waiting" },
          attentionText: "Waiting for review",
          showHeadLine: false,
          streamBusy: true,
        })}
        permission={null}
        actions={<button type="button">Review</button>}
        onStop={onStop}
      />,
    );
    expect(screen.getAllByTestId("session-cancel")).toHaveLength(1);
    fireEvent.click(screen.getByTestId("session-cancel"));
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith(true);
  });

  it("omits Stop on a waiting task when the stream is not busy", () => {
    mountHead(
      {
        state: "attention",
        tone: "waiting",
        taskAttention: { status: "waiting" },
        attentionText: "Waiting for review",
        showHeadLine: false,
        streamBusy: false,
      },
      { actions: <button type="button">Review</button> },
    );
    expect(screen.queryByTestId("session-cancel")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Review" })).toBeInTheDocument();
  });
});

describe("LiveHead working quiet lines", () => {
  it("leaves the operation to the transcript once the turn has activity", () => {
    mountHead({ state: "working", tone: "running", hasActivity: true });
    expect(screen.queryByTestId("session-head-tool")).not.toBeInTheDocument();
    expect(screen.queryByTestId("session-plan-step")).not.toBeInTheDocument();
    expect(screen.queryByTestId("session-head-thought")).not.toBeInTheDocument();
    expect(screen.queryByTestId("session-head-idle")).not.toBeInTheDocument();
  });

  it("says Thinking only before the first event, when the transcript is empty", () => {
    mountHead({ state: "working", tone: "running", hasActivity: false });
    expect(screen.getByTestId("session-head-idle")).toHaveTextContent("Thinking…");
  });

  it("shows Working as the primary label when state is working", () => {
    mountHead({ state: "working", tone: "running" });
    expect(screen.getByText("Working")).toBeInTheDocument();
  });

  it("shows Working without the server line while a busy stream is live", () => {
    const view = buildHeadView({
      session: liveSession(true),
      taskAttention: { status: "running", explanation: "Agent working" },
      hasActivity: true,
      activityAgeMs: 0,
      connected: true,
    });
    render(<LiveHead view={view} permission={null} onStop={noop} />);
    expect(screen.getByTestId("session-head-line")).toHaveTextContent("Working");
    expect(screen.queryByTestId("session-head-server-status")).not.toBeInTheDocument();
  });

  it("shows No recent activity with the Last update line for a busy stream gone quiet, even with a server explanation", () => {
    const view = buildHeadView({
      session: liveSession(true),
      taskAttention: { status: "running", explanation: "Background work running" },
      hasActivity: true,
      activityAgeMs: 61_000,
      connected: true,
    });
    render(<LiveHead view={view} permission={null} onStop={noop} />);
    expect(screen.getByTestId("session-head-line")).toHaveTextContent("No recent activity");
    expect(screen.queryByTestId("session-head-server-status")).not.toBeInTheDocument();
    expect(screen.queryByText("Background work running")).not.toBeInTheDocument();
    expect(screen.getByTestId("session-head-activity-age")).toHaveTextContent("Last update 1m ago");
  });

  it("shows Working plus the server explanation line, never the quiet line, when the stream is idle under running background work", () => {
    const view = buildHeadView({
      session: liveSession(false),
      taskAttention: { status: "running", explanation: "Background work running" },
      hasActivity: true,
      activityAgeMs: 10 * 60_000,
      connected: true,
    });
    render(<LiveHead view={view} permission={null} onStop={noop} />);
    expect(screen.getByTestId("session-head-line")).toHaveTextContent("Working");
    expect(screen.getByTestId("session-head-server-status")).toHaveTextContent("Background work running");
    expect(screen.queryByText("No recent activity")).not.toBeInTheDocument();
    expect(screen.queryByTestId("session-head-activity-age")).not.toBeInTheDocument();
    expect(screen.queryByText(/Last update/)).not.toBeInTheDocument();
  });
});

function liveSession(busy: boolean): ChatSessionView {
  return {
    conversation: [],
    turn: { busy, proseOpen: true },
    permission: { decision: null, resolvedIds: [] },
    elicitation: { decision: null, resolvedIds: [] },
    usage: { context: null },
    model: {},
    revision: 0,
  };
}

describe("buildHeadView", () => {
  it("derives task-level attention without BrowserTaskDetail", () => {
    const view = buildHeadView({
      session: {
        conversation: [],
        turn: { busy: false, proseOpen: true },
        permission: { decision: null, resolvedIds: [] },
        elicitation: { decision: null, resolvedIds: [] },
        usage: { context: null },
        model: {},
        revision: 0,
      },
      taskAttention: { status: "waiting", explanation: "Needs input" },
      hasActivity: false,
      activityAgeMs: 0,
      connected: true,
    });
    expect(view.state).toBe("attention");
    expect(view.showHeadLine).toBe(false);
    expect(view.attentionText).toBe("Needs input");
  });

  it("keeps the head line under task attention while the socket is down", () => {
    const view = buildHeadView({
      session: {
        conversation: [],
        turn: { busy: false, proseOpen: true },
        permission: { decision: null, resolvedIds: [] },
        elicitation: { decision: null, resolvedIds: [] },
        usage: { context: null },
        model: {},
        revision: 0,
      },
      taskAttention: { status: "waiting", explanation: "Needs input" },
      hasActivity: false,
      activityAgeMs: 0,
      connected: false,
    });
    expect(view.showHeadLine).toBe(true);

    mountHead({ ...view, state: view.state, connected: false });
    expect(screen.getByTestId("session-head-offline")).toBeInTheDocument();
  });
});
