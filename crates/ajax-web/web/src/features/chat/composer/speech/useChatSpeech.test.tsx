import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { renderHook, act } from "@testing-library/react";
import type { RefObject } from "react";
import { useChatSpeech } from "./useChatSpeech";

const speechTransports: Array<{
  sessionId: string;
  callbacks: {
    onReady?: (p: { pauseGracePeriodMs: number }) => void;
    onFinal?: (s: number, t: string) => void;
  };
}> = [];
let sessionCounter = 0;

vi.mock("@/shared/lib/speechTransport", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/shared/lib/speechTransport")>();
  return {
    ...actual,
    createBrowserSpeechPlatform: () => ({}),
    newSessionId: () => `speech-session-${(sessionCounter += 1)}`,
    createSpeechTransport: (
      _h: string,
      callbacks: (typeof speechTransports)[0]["callbacks"],
      _p: unknown,
      options?: { sessionId?: string },
    ) => {
      const sessionId = options?.sessionId ?? `speech-session-${sessionCounter}`;
      speechTransports.push({ sessionId, callbacks });
      return { start: vi.fn(async () => {}), stop: vi.fn(), cancel: vi.fn(), sessionId: () => sessionId };
    },
  };
});

function mountSpeech(initialDraft = "") {
  const draftRef = { current: initialDraft };
  const setDraft = vi.fn((v: string) => {
    draftRef.current = v;
  });
  const view = renderHook(() =>
    useChatSpeech({ handle: "web/fix-login", draftRef: draftRef as RefObject<string>, setDraft }),
  );
  return { view, draftRef, setDraft };
}

describe("useChatSpeech", () => {
  beforeEach(() => {
    speechTransports.length = 0;
    sessionCounter = 0;
  });

  afterEach(() => vi.clearAllMocks());

  it("ignores a second same-turn mic toggle and inserts finalized transcript into the draft", async () => {
    const { view } = mountSpeech();
    await act(async () => {
      view.result.current.toggleMic();
      view.result.current.toggleMic();
    });
    expect(speechTransports).toHaveLength(1);
    expect(view.result.current.speechModel.sessionId).toBe(speechTransports[0]?.sessionId);
    expect(view.result.current.speechModel.state).toBe("connecting");
    const spaced = mountSpeech("hello");
    await act(async () => {
      spaced.view.result.current.toggleMic();
    });
    const spacedTransport = speechTransports.at(-1);
    await act(async () => {
      spacedTransport?.callbacks.onReady?.({ pauseGracePeriodMs: 9000 });
      spacedTransport?.callbacks.onFinal?.(0, "world");
    });
    expect(spaced.draftRef.current).toBe("hello world");
    expect(spaced.setDraft).toHaveBeenCalledWith("hello world");
    const plain = mountSpeech();
    await act(async () => {
      plain.view.result.current.toggleMic();
    });
    const plainTransport = speechTransports.at(-1);
    await act(async () => {
      plainTransport?.callbacks.onReady?.({ pauseGracePeriodMs: 9000 });
      plainTransport?.callbacks.onFinal?.(0, "please fix the test");
    });
    expect(plain.draftRef.current).toBe("please fix the test");
  });
});