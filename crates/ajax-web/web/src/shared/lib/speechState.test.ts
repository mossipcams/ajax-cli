import { describe, expect, it } from "vitest";
import {
  DEFAULT_SPEECH_CONFIG,
  createSpeechInputModel,
  isStandalonePause,
  isStandaloneStartOver,
  speechReducer,
  type SpeechInputModel,
} from "./speechState";

const SID = "session-1";
const startListening = (sessionId = SID) =>
  speechReducer(
    speechReducer(createSpeechInputModel(), { type: "start", sessionId }),
    {
      type: "provider_ready",
      sessionId,
      pauseGracePeriodMs: DEFAULT_SPEECH_CONFIG.pauseGracePeriodMs,
    },
  );

const final = (
  model: SpeechInputModel,
  sequence: number,
  text: string,
  nowMs: number,
  sessionId = SID,
) => speechReducer(model, { type: "final", sessionId, sequence, text, nowMs });

const partial = (model: SpeechInputModel, text: string, sequence = 0) =>
  speechReducer(model, { type: "partial", sessionId: SID, sequence, text });

describe("speech state", () => {
  it("allows one active session and rejects duplicate starts", () => {
    const connecting = speechReducer(createSpeechInputModel(), { type: "start", sessionId: SID });
    expect(connecting.state).toBe("connecting");
    expect(speechReducer(connecting, { type: "start", sessionId: "session-2" })).toBe(connecting);
  });

  it.each([
    [isStandalonePause, "pause", true],
    [isStandalonePause, "Pause.", true],
    [isStandalonePause, "Pause,", true],
    [isStandalonePause, "Pause!", true],
    [isStandalonePause, "Pause?", true],
    [isStandalonePause, "PAUSE", true],
    [isStandalonePause, "Add a pause between retries.", false],
    [isStandalonePause, "Pause the build after the tests.", false],
    [isStandalonePause, "The pause command is broken.", false],
    [isStandalonePause, "Create a pause command.", false],
    [isStandaloneStartOver, "start over", true],
    [isStandaloneStartOver, "Start over.", true],
    [isStandaloneStartOver, "start fresh", true],
    [isStandaloneStartOver, "Start fresh!", true],
    [isStandaloneStartOver, "please start over now", false],
  ] as const)("%p %#", (fn, text, expected) => {
    expect(fn(text)).toBe(expected);
  });

  it("clears finals on standalone start over / start fresh and continues sequences", () => {
    expect(isStandalonePause("start over")).toBe(false);
    let model = final(final(startListening(), 0, "Hello", 1000), 1, "world", 1100);
    expect(model.finalTranscript).toBe("Hello world");
    model = final(model, 2, "Start over.", 1200);
    expect(model.state).toBe("listening");
    expect(model.finalTranscript).toBe("");
    expect(model.finalSegments).toEqual({});
    expect(model.nextExpectedSequence).toBe(3);
    model = final(model, 3, "Again", 1300);
    expect(model.finalTranscript).toBe("Again");
  });

  it("handles pause grace, comma pause finals, sentences, and speech cancel", () => {
    const commaPause = final(startListening(), 0, "Pause,", 1000);
    expect(commaPause.state).toBe("pause_pending");
    expect(commaPause.finalTranscript).toBe("");
    expect(commaPause.partialTranscript).toBe("");
    expect(commaPause.pauseDeadlineMs).toBe(1000 + DEFAULT_SPEECH_CONFIG.pauseGracePeriodMs);

    const listening = speechReducer(speechReducer(createSpeechInputModel(), {
      type: "start",
      sessionId: SID,
    }), {
      type: "provider_ready",
      sessionId: SID,
      pauseGracePeriodMs: 4000,
    });
    expect(final(listening, 0, "pause", 1000).pauseDeadlineMs).toBe(5000);

    const paused = final(startListening(), 0, "pause", 1000);
    const ignored = final(paused, 1, "Late phrase.", 1100);
    expect(ignored).toBe(paused);
    expect(ignored.finalTranscript).toBe("");
    expect(ignored.finalSegments).toEqual({});

    const sentence = final(startListening(), 0, "Add a pause between retries.", 1000);
    expect(sentence.state).toBe("listening");
    expect(sentence.finalTranscript).toBe("Add a pause between retries.");

    const resumed = speechReducer(paused, { type: "speech_started", sessionId: SID });
    expect(resumed.state).toBe("listening");
    expect(resumed.pauseDeadlineMs).toBeUndefined();
    expect(
      speechReducer(resumed, {
        type: "pause_elapsed",
        sessionId: SID,
        timerToken: paused.pauseTimerToken!,
      }),
    ).toBe(resumed);
  });

  it("honors request_stop and ignores stale sessions or connecting state", () => {
    const listening = startListening();
    expect(speechReducer(listening, { type: "request_stop", sessionId: SID }).state).toBe(
      "finalizing",
    );
    const paused = final(listening, 0, "pause", 1000);
    expect(speechReducer(paused, { type: "request_stop", sessionId: SID }).state).toBe("finalizing");
    const other = startListening("session-2");
    expect(speechReducer(other, { type: "request_stop", sessionId: SID })).toBe(other);
    const connecting = speechReducer(createSpeechInputModel(), { type: "start", sessionId: SID });
    expect(speechReducer(connecting, { type: "request_stop", sessionId: SID })).toBe(connecting);
  });

  it("finalizes after pause timer and preserves finals on cancel", () => {
    const paused = final(startListening(), 0, "pause", 1000);
    const finalizing = speechReducer(paused, {
      type: "pause_elapsed",
      sessionId: SID,
      timerToken: paused.pauseTimerToken!,
    });
    expect(finalizing.state).toBe("finalizing");
    expect(
      speechReducer(finalizing, { type: "finalization_complete", sessionId: SID }).state,
    ).toBe("idle");
    const cancelled = speechReducer(final(startListening(), 0, "Keep this.", 1000), {
      type: "cancel",
      sessionId: SID,
    });
    expect(cancelled.state).toBe("idle");
    expect(cancelled.finalTranscript).toBe("Keep this.");
  });

  it("orders finals by sequence and ignores duplicates and gaps", () => {
    let model = partial(partial(startListening(), "Hello wor"), "Hello world");
    expect(model.partialTranscript).toBe("Hello world");
    model = final(model, 1, "world.", 1000);
    expect(model.finalTranscript).toBe("");
    expect(model.nextExpectedSequence).toBe(0);
    model = final(model, 0, "Hello", 1100);
    expect(model.finalTranscript).toBe("Hello world.");
    expect(model.nextExpectedSequence).toBe(2);
    expect(model.partialTranscript).toBe("");
    expect(final(model, 0, "Hello", 1200)).toBe(model);

    model = final(startListening(), 2, "three", 1000);
    expect(model.finalTranscript).toBe("");
    model = final(model, 0, "one", 1100);
    expect(model.finalTranscript).toBe("one");
    model = final(model, 1, "two", 1200);
    expect(model.finalTranscript).toBe("one two three");
    expect(model.nextExpectedSequence).toBe(3);
  });

  it("ignores stale session and timer events", () => {
    const model = startListening("session-2");
    expect(final(model, 0, "stale", 1000, "session-1")).toBe(model);
    expect(
      speechReducer(model, {
        type: "pause_elapsed",
        sessionId: "session-2",
        timerToken: 99,
      }),
    ).toBe(model);
  });

  it("recovers from errors with a fresh session", () => {
    const errored = speechReducer(startListening(), {
      type: "error",
      sessionId: SID,
      message: "Microphone permission denied.",
    });
    expect(errored.state).toBe("error");
    expect(errored.errorMessage).toBe("Microphone permission denied.");
    const retry = speechReducer(
      speechReducer(startListening(), {
        type: "error",
        sessionId: SID,
        message: "Provider unavailable.",
      }),
      { type: "start", sessionId: "session-2" },
    );
    expect(retry.state).toBe("connecting");
    expect(retry.sessionId).toBe("session-2");
    expect(retry.errorMessage).toBeUndefined();
  });

  it("walks the full dictation lifecycle into idle without submitting", () => {
    let model = speechReducer(createSpeechInputModel(), { type: "start", sessionId: SID });
    expect(model.state).toBe("connecting");
    expect(partial(model, "too early").partialTranscript).toBe("");
    model = speechReducer(model, { type: "provider_ready", sessionId: SID, pauseGracePeriodMs: 9_000 });
    expect(model.state).toBe("listening");
    model = partial(model, "Hello wor");
    expect(model.partialTranscript).toBe("Hello wor");
    expect(model.finalTranscript).toBe("");
    model = final(model, 0, "Hello world", 1_000);
    expect(model.finalTranscript).toBe("Hello world");
    expect(model.partialTranscript).toBe("");
    model = final(model, 1, "and more", 1_100);
    expect(model.finalTranscript).toBe("Hello world and more");
    expect(model.state).toBe("listening");
    model = final(model, 2, "Pause.", 1_200);
    expect(model.state).toBe("pause_pending");
    expect(model.finalTranscript).toBe("Hello world and more");
    expect(model.pauseDeadlineMs).toBe(1_200 + 9_000);
    model = speechReducer(model, { type: "speech_started", sessionId: SID });
    expect(model.state).toBe("listening");
    expect(model.pauseDeadlineMs).toBeUndefined();
    model = final(model, 3, "pause", 2_000);
    const pauseToken = model.pauseTimerToken;
    expect(model.state).toBe("pause_pending");
    expect(pauseToken).toBeDefined();
    model = speechReducer(model, {
      type: "pause_elapsed",
      sessionId: SID,
      timerToken: pauseToken!,
    });
    expect(model.state).toBe("finalizing");
    model = speechReducer(model, { type: "finalization_complete", sessionId: SID });
    expect(model.state).toBe("idle");
    expect(model.sessionId).toBeUndefined();
    expect(model.finalTranscript).toBe("Hello world and more");
    expect(model.partialTranscript).toBe("");
    expect(model.finalTranscript.includes("\n")).toBe(false);
    expect(model.finalTranscript.includes("\r")).toBe(false);
  });
});