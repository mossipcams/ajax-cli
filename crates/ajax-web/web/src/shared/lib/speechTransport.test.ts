import { describe, expect, it, vi } from "vitest";
import {
  createBrowserSpeechPlatform,
  createSpeechTransport,
  encodeSpeechAudioFrame,
  floatSamplesToPcm16,
  isMicrophonePermissionDenied,
  type SpeechTransportCallbacks,
  type SpeechTransportPlatform,
  type SpeechTransportSocket,
} from "./speechTransport";

type Listener = (event: Event | MessageEvent) => void;

function fakeSocket() {
  const listeners = new Map<string, Set<Listener>>();
  const socket = {
    readyState: 0,
    bufferedAmount: 0,
    sent: [] as Array<string | ArrayBuffer | Uint8Array>,
    send(data: string | ArrayBuffer | Uint8Array) {
      this.sent.push(data);
    },
    close: vi.fn(),
    addEventListener(type: string, listener: Listener) {
      const set = listeners.get(type) ?? new Set<Listener>();
      set.add(listener);
      listeners.set(type, set);
    },
    removeEventListener(type: string, listener: Listener) {
      listeners.get(type)?.delete(listener);
    },
    emit(type: string, event: Event | MessageEvent = new Event(type)) {
      for (const listener of listeners.get(type) ?? []) listener(event);
    },
  };
  return socket as SpeechTransportSocket & typeof socket;
}

function platformFor(socket = fakeSocket()) {
  const track = { stop: vi.fn() };
  const capture = { stop: vi.fn(), emit: (_samples: Float32Array) => {} };
  const platform: SpeechTransportPlatform = {
    getUserMedia: vi.fn(async () => ({ getTracks: () => [track] }) as unknown as MediaStream),
    openSocket: vi.fn(() => socket),
    createAudioCapture: vi.fn((_stream, onSamples) => {
      capture.emit = onSamples;
      return capture;
    }),
    onVisibilityChange: vi.fn(() => () => {}),
  };
  return { platform, track, capture, socket };
}

function callbacks(): SpeechTransportCallbacks {
  return {
    onReady: vi.fn(),
    onPartial: vi.fn(),
    onFinal: vi.fn(),
    onSpeechStarted: vi.fn(),
    onSpeechEnded: vi.fn(),
    onError: vi.fn(),
    onClosed: vi.fn(),
  };
}

function readSeq(frame: string | ArrayBuffer | Uint8Array) {
  const bytes =
    typeof frame === "string"
      ? new TextEncoder().encode(frame)
      : frame instanceof Uint8Array
        ? frame
        : new Uint8Array(frame);
  return new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(0, false);
}

function audioFrames(sent: Array<string | ArrayBuffer | Uint8Array>) {
  return sent.filter((item) => typeof item !== "string");
}

function emit(socket: ReturnType<typeof fakeSocket>, sessionId: string | undefined, type: string, extra = {}) {
  socket.emit(
    "message",
    new MessageEvent("message", {
      data: JSON.stringify({ version: 1, type, sessionId, ...extra }),
    }),
  );
}

async function open(parts = platformFor(), transportOpts?: { sessionId?: string }) {
  const events = callbacks();
  const transport = createSpeechTransport("web/fix-login", events, parts.platform, transportOpts);
  const pending = transport.start();
  parts.socket.readyState = 1;
  parts.socket.emit("open");
  await pending;
  return { events, transport, ...parts };
}

const sample = () => new Float32Array([0.3, 0.3, 0.3, 0.3]);

describe("speech transport", () => {
  it.each([
    [new DOMException("denied", "NotAllowedError"), true],
    [new Error("Permission denied by user"), true],
    [new Error("Web Audio is unavailable"), false],
  ] as const)("detects microphone permission denial %#", (err, denied) => {
    expect(isMicrophonePermissionDenied(err)).toBe(denied);
  });

  it("rejects mic permission denial without onError or onClosed", async () => {
    const parts = platformFor();
    const events = callbacks();
    vi.mocked(parts.platform.getUserMedia).mockRejectedValue(
      new DOMException("Permission denied", "NotAllowedError"),
    );
    await expect(createSpeechTransport("web/fix-login", events, parts.platform).start()).rejects
      .toThrow();
    expect(events.onError).not.toHaveBeenCalled();
    expect(events.onClosed).not.toHaveBeenCalled();
    expect(parts.platform.openSocket).not.toHaveBeenCalled();
  });

  it("frames raw PCM with a sequence prefix and prevents duplicate starts", async () => {
    const parts = platformFor();
    const transport = createSpeechTransport("web/fix-login", callbacks(), parts.platform);
    const first = transport.start();
    expect(transport.start()).toBe(first);
    parts.socket.readyState = 1;
    parts.socket.emit("open");
    await first;
    expect(parts.socket.sent[0]).toContain('"type":"stt.start"');
    expect(parts.socket.sent[0]).not.toContain('"language"');
    const frame = encodeSpeechAudioFrame(42, new Int16Array([1, -2]));
    expect(new Uint8Array(frame).slice(0, 4)).toEqual(new Uint8Array([0, 0, 0, 42]));
    expect(new Uint8Array(frame).byteLength).toBe(8);
    const pcm = floatSamplesToPcm16(new Float32Array([0, 1, 0, -1]), 32_000);
    expect(pcm.length).toBe(2);
    expect(pcm[0]).toBeGreaterThan(0);
    expect(pcm[1]).toBeLessThan(0);
  });

  it("forwards STT events and honors speech_started boundaries", async () => {
    const { socket, events, transport, capture } = await open();
    emit(socket, "wrong-session", "stt.partial", { sequence: 1, text: "stale" });
    emit(socket, transport.sessionId(), "stt.partial", { sequence: 1, text: "ask cursor" });
    expect(events.onPartial).toHaveBeenCalledWith(1, "ask cursor");
    expect(events.onPartial).not.toHaveBeenCalledWith(1, "stale");
    capture.emit(sample());
    expect(events.onSpeechStarted).not.toHaveBeenCalled();
    emit(socket, transport.sessionId(), "stt.speech_started");
    expect(events.onSpeechStarted).toHaveBeenCalledTimes(1);
    emit(socket, transport.sessionId(), "stt.speech_ended");
    expect(events.onSpeechEnded).toHaveBeenCalledTimes(1);
  });

  it.each([
    [{ pauseGracePeriodMs: 4000 }, { pauseGracePeriodMs: 4000, finalizationTimeoutMs: 5000 }],
    [
      { pauseGracePeriodMs: 4000, finalizationTimeoutMs: 3000 },
      { pauseGracePeriodMs: 4000, finalizationTimeoutMs: 3000 },
    ],
    [{ pauseGracePeriodMs: 4000 }, { pauseGracePeriodMs: 4000, finalizationTimeoutMs: 5000 }],
    [{}, { pauseGracePeriodMs: 9000, finalizationTimeoutMs: 5000 }],
  ] as const)("passes stt.ready config %#", async (payload, expected) => {
    const { socket, events, transport } = await open();
    emit(socket, transport.sessionId(), "stt.ready", payload);
    expect(events.onReady).toHaveBeenCalledWith(expected);
  });

  it("releases resources when visibility, capture, or provider errors occur", async () => {
    const visParts = platformFor();
    let visibilityHandler = () => {};
    vi.mocked(visParts.platform.onVisibilityChange!).mockImplementation((handler) => {
      visibilityHandler = handler;
      return () => {};
    });
    const visible = await open(visParts);
    visibilityHandler();
    expect(visible.events.onError).toHaveBeenCalledWith(expect.stringContaining("background"));
    expect(visParts.capture.stop).toHaveBeenCalled();
    expect(visParts.track.stop).toHaveBeenCalled();
    expect(visParts.socket.close).toHaveBeenCalled();

    const capParts = platformFor();
    const capEvents = callbacks();
    vi.mocked(capParts.platform.createAudioCapture).mockImplementation(() => {
      throw new Error("Web Audio is unavailable in this browser");
    });
    const capPending = createSpeechTransport("web/fix-login", capEvents, capParts.platform).start();
    capParts.socket.readyState = 1;
    capParts.socket.emit("open");
    await expect(capPending).rejects.toThrow("Web Audio is unavailable");
    expect(capEvents.onError).toHaveBeenCalledWith("Web Audio is unavailable in this browser");
    expect(capParts.track.stop).toHaveBeenCalled();
    expect(capParts.socket.close).toHaveBeenCalled();

    const err = await open(undefined, { sessionId: "sess-err" });
    emit(err.socket, "sess-err", "stt.error", {
      code: "provider_error",
      message: "stt sidecar exited",
    });
    expect(err.events.onError).toHaveBeenCalledWith("stt sidecar exited");
    expect(err.track.stop).toHaveBeenCalled();
    expect(err.capture.stop).toHaveBeenCalled();
    expect(err.socket.close).toHaveBeenCalled();
    expect(err.transport.sessionId()).toBeUndefined();
  });

  it("closes on stop fallback timers and stt.closed without duplicate onClosed", async () => {
    vi.useFakeTimers();
    try {
      const custom = await open();
      emit(custom.socket, custom.transport.sessionId(), "stt.ready", { finalizationTimeoutMs: 3000 });
      custom.transport.stop();
      vi.advanceTimersByTime(2_999);
      expect(custom.socket.close).not.toHaveBeenCalled();
      vi.advanceTimersByTime(2);
      expect(custom.socket.close).toHaveBeenCalled();

      const waiting = await open();
      waiting.transport.stop();
      expect(waiting.capture.stop).toHaveBeenCalled();
      expect(waiting.socket.close).not.toHaveBeenCalled();
      vi.advanceTimersByTime(5_001);
      expect(waiting.socket.close).toHaveBeenCalled();

      const closed = await open();
      closed.transport.stop();
      expect(closed.events.onClosed).not.toHaveBeenCalled();
      emit(closed.socket, closed.transport.sessionId(), "stt.closed");
      expect(closed.events.onClosed).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(5_001);
      expect(closed.events.onClosed).toHaveBeenCalledTimes(1);

      const once = await open();
      once.transport.stop();
      emit(once.socket, once.transport.sessionId(), "stt.closed");
      vi.advanceTimersByTime(5_001);
      expect(once.events.onClosed).toHaveBeenCalledTimes(1);
      expect(once.socket.close).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("queues audio under backpressure and advances sequence after drain", async () => {
    const { socket, capture, track, events } = await open();
    const controlCount = socket.sent.length;
    socket.bufferedAmount = 64_001;
    capture.emit(sample());
    expect(audioFrames(socket.sent)).toHaveLength(0);
    socket.bufferedAmount = 0;
    capture.emit(sample());
    expect(readSeq(audioFrames(socket.sent)[0]!)).toBe(0);
    expect(audioFrames(socket.sent).length).toBeGreaterThanOrEqual(2);
    expect(socket.sent.length).toBeGreaterThan(controlCount);
    socket.bufferedAmount = 64_001;
    capture.emit(sample());
    expect(audioFrames(socket.sent).length).toBeGreaterThanOrEqual(2);
    socket.bufferedAmount = 0;
    capture.emit(sample());
    const frames = audioFrames(socket.sent);
    expect(frames.length).toBeGreaterThanOrEqual(3);
    expect(readSeq(frames[1]!)).toBe(1);
    expect(readSeq(frames[2]!)).toBe(2);
    expect(events.onError).not.toHaveBeenCalled();
    expect(track.stop).not.toHaveBeenCalled();
  });

  it("mutes ScriptProcessor output and fails on queue overflow", async () => {
    const muteGain = { gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() };
    const processor = { connect: vi.fn(), disconnect: vi.fn() };
    const source = { connect: vi.fn(), disconnect: vi.fn() };
    const destination = { connect: vi.fn() };
    const ctx = {
      destination,
      sampleRate: 48_000,
      createMediaStreamSource: vi.fn(() => source),
      createScriptProcessor: vi.fn(() => processor),
      createGain: vi.fn(() => muteGain),
      resume: vi.fn(async () => {}),
      close: vi.fn(async () => {}),
    };
    const original = window.AudioContext;
    window.AudioContext = class {
      destination = ctx.destination;
      sampleRate = ctx.sampleRate;
      createMediaStreamSource = ctx.createMediaStreamSource;
      createScriptProcessor = ctx.createScriptProcessor;
      createGain = ctx.createGain;
      resume = ctx.resume;
      close = ctx.close;
    } as unknown as typeof AudioContext;
    try {
      const capture = createBrowserSpeechPlatform().createAudioCapture(
        { getTracks: () => [] } as unknown as MediaStream,
        vi.fn(),
      );
      expect(muteGain.gain.value).toBe(0);
      expect(source.connect).toHaveBeenCalledWith(processor);
      expect(processor.connect).toHaveBeenCalledWith(muteGain);
      expect(muteGain.connect).toHaveBeenCalledWith(destination);
      capture.stop();
      expect(processor.disconnect).toHaveBeenCalled();
      expect(muteGain.disconnect).toHaveBeenCalled();
      expect(source.disconnect).toHaveBeenCalled();
      expect(ctx.close).toHaveBeenCalled();
    } finally {
      window.AudioContext = original;
    }

    const overflow = await open();
    overflow.socket.bufferedAmount = 64_001;
    for (let i = 0; i < 110; i += 1) {
      overflow.capture.emit(sample());
      if ((overflow.events.onError as ReturnType<typeof vi.fn>).mock.calls.length > 0) break;
    }
    expect(overflow.events.onError).toHaveBeenCalled();
    const message = String(
      (overflow.events.onError as ReturnType<typeof vi.fn>).mock.calls[0]?.[0] ?? "",
    );
    expect(message.toLowerCase()).toContain("backpressure");
    expect(overflow.track.stop).toHaveBeenCalled();
    expect(overflow.socket.close).toHaveBeenCalled();
  });
});