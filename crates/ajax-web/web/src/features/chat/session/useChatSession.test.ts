import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as webSessionTransport from "./transport/public";
import { useChatSession } from "./useChatSession";

type Snapshot = NonNullable<Parameters<webSessionTransport.WebSessionTransportCallbacks["onSnapshot"]>[0]>;

function mockTransport(
  callbacks: webSessionTransport.WebSessionTransportCallbacks[],
): webSessionTransport.WebSessionTransport {
  const transport: webSessionTransport.WebSessionTransport = {
    sendPrompt: vi.fn(() => "prompt-1"),
    sendCancel: vi.fn(),
    sendClear: vi.fn(),
    setModel: vi.fn(),
    setConfigOption: vi.fn(),
    respondPermission: vi.fn(),
    respondElicitation: vi.fn(),
    dispose: vi.fn(),
  };
  vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation(
    (_handle, nextCallbacks) => {
      callbacks.push(nextCallbacks);
      return transport;
    },
  );
  return transport;
}

function modelSnapshot(
  model: string,
  cursor: number,
  choices: Array<{ value: string; name: string }>,
): Snapshot {
  return {
    type: "snapshot",
    protocolVersion: 2,
    cursor,
    model,
    sessionConfigOptions: [
      {
        id: "model",
        category: "model",
        name: "Model",
        type: "select",
        currentValue: model,
        choices,
      },
    ],
    turnState: "idle",
    reset: false,
  };
}

describe("useChatSession", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    sessionStorage.clear();
    localStorage.clear();
  });

  it("clears the session outbox when the task mutates", () => {
    sessionStorage.setItem(
      "ajax.web.session.outbox.web%2Ffix-login",
      JSON.stringify([{ text: "queued", clientMessageId: "c1" }]),
    );
    const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
    const transport = mockTransport(callbacks);
    vi.spyOn(webSessionTransport, "connectWebSessionTransport").mockImplementation(
      (_handle, nextCallbacks) => {
        callbacks.push(nextCallbacks);
        nextCallbacks.onReady("auto");
        return transport;
      },
    );

    const onMutated = vi.fn();
    const { result, unmount } = renderHook(() =>
      useChatSession({
        handle: "web/fix-login",
        detail: null,
        onMutated,
      }),
    );

    act(() => result.current.onMutated());

    expect(sessionStorage.getItem("ajax.web.session.outbox.web%2Ffix-login")).toBeNull();
    expect(onMutated).toHaveBeenCalledOnce();
    unmount();
  });

  it.each([
    {
      label: "#931 keeps pessimistic chips until the host snapshot confirms",
      initial: "gpt-5.6-sol-medium",
      choices: [
        { value: "gpt-5.6-sol-medium", name: "GPT 5.6" },
        { value: "claude-opus-5", name: "Opus" },
      ],
      pending: "claude-opus-5",
      confirmed: "claude-opus-5",
      confirmedChoices: [
        { value: "gpt-5.6-sol-medium", name: "GPT 5.6" },
        { value: "claude-opus-5", name: "Opus" },
      ],
    },
    {
      label: "keeps pessimistic Cursor catalog picks until the host snapshot confirms",
      initial: "cursor-grok-4.6-high",
      choices: [{ value: "cursor-grok-4.6-high", name: "Grok 4.6 High" }],
      pending: "cursor-grok-4.6-xhigh",
      confirmed: "cursor-grok-4.6-xhigh",
      confirmedChoices: [{ value: "cursor-grok-4.6-xhigh", name: "Grok 4.6 Extra High" }],
    },
  ])("$label", ({ initial, choices, pending, confirmed, confirmedChoices }) => {
    const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
    const transport = mockTransport(callbacks);
    const { result, unmount } = renderHook(() =>
      useChatSession({ handle: "web/fix-login", detail: null }),
    );

    act(() => callbacks[0]?.onSnapshot(modelSnapshot(initial, 0, choices)));
    expect(result.current.sessionModel).toBe(initial);

    act(() => result.current.applyConfigOption("model", pending));
    expect(result.current.sessionModel).toBe(initial);
    expect(transport.setConfigOption).toHaveBeenCalledWith("model", pending);

    act(() => callbacks[0]?.onSnapshot(modelSnapshot(confirmed, 1, confirmedChoices)));
    expect(result.current.sessionModel).toBe(confirmed);
    unmount();
  });

  it("keeps the host model when a snapshot advertises only Fast", () => {
    const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
    mockTransport(callbacks);
    const { result, unmount } = renderHook(() =>
      useChatSession({ handle: "web/fix-login", detail: null }),
    );

    act(() =>
      callbacks[0]?.onSnapshot({
        type: "snapshot",
        protocolVersion: 2,
        cursor: 0,
        model: "composer-2.5",
        sessionConfigOptions: [
          {
            id: "fast",
            category: "model_config",
            name: "Fast",
            type: "boolean",
            currentValue: false,
            choices: [],
          },
        ],
        turnState: "idle",
        reset: false,
      }),
    );

    expect(result.current.sessionModel).toBe("composer-2.5");
    unmount();
  });

  it("surfaces config apply failures without moving chips", () => {
    const onConfigError = vi.fn();
    const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
    mockTransport(callbacks);

    const { unmount } = renderHook(() =>
      useChatSession({ handle: "web/fix-login", detail: null, onConfigError }),
    );

    act(() =>
      callbacks[0]?.onEvent({
        type: "error",
        message: "config option model was refused — harness is running gpt-5.6-sol-medium",
      }),
    );
    expect(onConfigError).toHaveBeenCalled();
    unmount();
  });

  it("does not seed the in-session picker from localStorage (#931)", () => {
    const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
    mockTransport(callbacks);

    const { result, unmount } = renderHook(() =>
      useChatSession({ handle: "web/fix-login", detail: null }),
    );

    act(() => callbacks[0]?.onReady("gpt-5.6-sol-medium"));
    expect(result.current.sessionModel).toBe("gpt-5.6-sol-medium");
    expect(result.current.sessionModel).not.toBe("composer-2.5");
    unmount();
  });

  it.each([
    {
      kind: "permission" as const,
      setup: (callbacks: webSessionTransport.WebSessionTransportCallbacks[]) => {
        callbacks[0]?.onEvent({
          type: "permission_request",
          requestId: "7",
          title: "Run tests?",
          detail: "cargo test",
        });
      },
      decisionMatch: { requestId: "7", title: "Run tests?", detail: "cargo test" },
      respond: (
        result: ReturnType<typeof renderHook<ReturnType<typeof useChatSession>>>["result"],
        transport: webSessionTransport.WebSessionTransport,
      ) => {
        act(() => result.current.respondPermission(true));
        expect(transport.respondPermission).toHaveBeenCalledWith("7", true);
      },
      conversationMatch: { kind: "permission", requestId: "7", resolved: true },
    },
    {
      kind: "elicitation" as const,
      setup: (callbacks: webSessionTransport.WebSessionTransportCallbacks[]) => {
        const schema = {
          type: "object",
          properties: { target: { type: "string", title: "Target" } },
          required: ["target"],
        };
        callbacks[0]?.onEvent({
          type: "elicitation_request",
          requestId: "e7",
          message: "Pick a target",
          schema,
        });
      },
      decisionMatch: { requestId: "e7", message: "Pick a target" },
      respond: (
        result: ReturnType<typeof renderHook<ReturnType<typeof useChatSession>>>["result"],
        transport: webSessionTransport.WebSessionTransport,
      ) => {
        act(() => result.current.respondElicitation("accept", { target: "staging" }));
        expect(transport.respondElicitation).toHaveBeenCalledWith("e7", "accept", {
          target: "staging",
        });
      },
      conversationMatch: { kind: "elicitation", requestId: "e7", resolved: true },
    },
  ])(
    "clears the $kind head immediately when the operator answers",
    ({ setup, decisionMatch, respond, conversationMatch }) => {
      const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
      const transport = mockTransport(callbacks);

      const { result, unmount } = renderHook(() =>
        useChatSession({ handle: "web/fix-login", detail: null }),
      );

      act(() => callbacks[0]?.onReady("auto"));
      act(() => setup(callbacks));
      const decisionKey = conversationMatch.kind === "permission" ? "permission" : "elicitation";
      expect(result.current.view[decisionKey].decision).toMatchObject(decisionMatch);

      respond(result, transport);
      expect(result.current.view[decisionKey].decision).toBeNull();
      expect(result.current.view.conversation[0]).toMatchObject(conversationMatch);
      unmount();
    },
  );

  it("keeps advertised config chips until the host snapshot confirms", () => {
    const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
    const transport = mockTransport(callbacks);
    const liveOptions = [
      {
        id: "model",
        category: "model",
        name: "Model",
        type: "select",
        currentValue: "grok-4.6",
        choices: [
          { value: "grok-4.6", name: "Grok 4.6" },
          { value: "gpt-5.6-sol", name: "GPT-5.6-Sol" },
        ],
      },
    ];

    const { result, unmount } = renderHook(() =>
      useChatSession({ handle: "web/fix-login", detail: null }),
    );

    act(() =>
      callbacks[0]?.onSnapshot({
        type: "snapshot",
        protocolVersion: 2,
        cursor: 0,
        model: "grok-4.6",
        sessionConfigOptions: liveOptions,
        turnState: "idle",
        reset: false,
      }),
    );
    expect(result.current.sessionModel).toBe("grok-4.6");
    expect(result.current.sessionConfigOptions?.[0]?.currentValue).toBe("grok-4.6");

    act(() => result.current.applyConfigOption("model", "gpt-5.6-sol"));
    expect(result.current.sessionModel).toBe("grok-4.6");
    expect(result.current.sessionConfigOptions?.[0]?.currentValue).toBe("grok-4.6");
    expect(transport.setConfigOption).toHaveBeenCalledWith("model", "gpt-5.6-sol");

    act(() =>
      callbacks[0]?.onSnapshot({
        type: "snapshot",
        protocolVersion: 2,
        cursor: 1,
        model: "gpt-5.6-sol",
        sessionConfigOptions: [{ ...liveOptions[0]!, currentValue: "gpt-5.6-sol" }],
        turnState: "idle",
        reset: false,
      }),
    );
    expect(result.current.sessionModel).toBe("gpt-5.6-sol");
    expect(result.current.sessionConfigOptions?.[0]?.currentValue).toBe("gpt-5.6-sol");
    unmount();
  });

  it("exposes a stable reducer dispatcher for prepending history", () => {
    const callbacks: webSessionTransport.WebSessionTransportCallbacks[] = [];
    mockTransport(callbacks);
    const { result, unmount } = renderHook(() =>
      useChatSession({ handle: "web/fix-login", detail: null }),
    );
    const dispatch = result.current.dispatch;
    act(() => dispatch({ type: "event", event: { type: "history_bounds", from: 100, floor: 0 } }));
    act(() => dispatch({ type: "event", event: {
      type: "prepend", from: 10, events: [{ type: "user_message", text: "Older", itemId: "old" }],
    } }));
    expect(result.current.dispatch).toBe(dispatch);
    expect(result.current.view.serverHistory).toEqual({ from: 10, floor: 0 });
    expect(result.current.view.conversation).toEqual([
      expect.objectContaining({ kind: "prose", role: "user", text: "Older" }),
    ]);
    unmount();
  });
});