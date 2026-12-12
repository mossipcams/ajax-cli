import {
  MAX_QUEUED_PROMPTS,
  OPEN_FAILURE,
  PROMPT_TOO_LONG,
  type PendingPrompt,
  type SocketListener,
  type WebSessionServerEvent,
  type WebSessionTransport,
  type WebSessionTransportCallbacks,
  type WebSessionTransportPlatform,
} from "./contracts";
import {
  createBrowserWebSessionPlatform,
  newPromptId,
  OPEN_READY_STATE,
  sessionSocketUrl,
  waitForSocketOpen,
} from "./commands";
import { clearSessionCursor, frameFits, readOutbox, writeOutbox } from "./outbox";
import { parseServerFrame } from "./parse";

const QUEUE_FULL = "The prompt queue is full. Wait for a pending message to be accepted and try again.";

export function connectWebSessionTransport(
  handle: string,
  callbacks: WebSessionTransportCallbacks,
  platform: WebSessionTransportPlatform = createBrowserWebSessionPlatform(),
  model?: string,
  resumeCursor?: number,
): WebSessionTransport {
  let socket: ReturnType<WebSessionTransportPlatform["openSocket"]> | undefined;
  let ready = false;
  let disposed = false;
  let replayEnd: { cursor: number; settled: WebSessionServerEvent } | undefined;
  let inlineReplayCursors: Set<number> | undefined;
  let inlineTranscriptFloor: number | undefined;
  const stored = readOutbox(handle);
  const pendingPrompts = stored.filter(frameFits);
  if (pendingPrompts.length !== stored.length) writeOutbox(handle, pendingPrompts);
  clearSessionCursor(handle);

  const removeQueuedPrompt = (id: string) => {
    const index = pendingPrompts.findIndex((prompt) => prompt.clientMessageId === id);
    if (index < 0) return;
    pendingPrompts.splice(index, 1);
    writeOutbox(handle, pendingPrompts);
  };

  const acknowledgePrompt = (event: WebSessionServerEvent) => {
    if (event.type === "prompt_accepted") removeQueuedPrompt(event.clientMessageId);
  };

  const messageListener: SocketListener = (event) => {
    const messageEvent = event as MessageEvent;
    if (typeof messageEvent.data !== "string") return;
    const frame = parseServerFrame(messageEvent.data);
    if (!frame) return;

    if (frame.kind === "snapshot") {
      const inlineTranscript = frame.snapshot.transcript;
      const consumesInlineTranscript =
        inlineTranscript !== undefined && callbacks.onSnapshot !== undefined;
      if (consumesInlineTranscript) {
        inlineReplayCursors = new Set(inlineTranscript.map(({ cursor }) => cursor));
        inlineTranscriptFloor = frame.snapshot.transcriptFrom;
        callbacks.onCursorAdvance?.(frame.snapshot.cursor);
        inlineTranscript.forEach((entry) => acknowledgePrompt(entry.event));
      }
      callbacks.onSnapshot?.(frame.snapshot);
      if (frame.snapshot.agentPending === true) {
        callbacks.onAgentPending?.();
        return;
      }
      const readyEvent: WebSessionServerEvent = {
        type: "ready",
        model: frame.snapshot.model,
        busy: frame.snapshot.turnState === "busy",
        reset: frame.snapshot.reset,
      };
      if (ready) {
        if (frame.snapshot.reset && !consumesInlineTranscript) {
          callbacks.onEvent({ ...readyEvent, reset: true });
        }
        callbacks.onReady(frame.snapshot.model.trim() || "auto");
        return;
      }
      ready = true;
      if (!consumesInlineTranscript) {
        replayEnd = { cursor: frame.snapshot.cursor, settled: { ...readyEvent, reset: false } };
        callbacks.onEvent(readyEvent);
        if (frame.snapshot.pendingPermission) {
          const pending = frame.snapshot.pendingPermission;
          callbacks.onEvent({
            type: "permission_request",
            requestId: pending.requestId,
            ...(pending.title !== undefined ? { title: pending.title } : {}),
            ...(pending.detail !== undefined ? { detail: pending.detail } : {}),
          });
        }
        if (frame.snapshot.pendingElicitation) {
          callbacks.onEvent({ type: "elicitation_request", ...frame.snapshot.pendingElicitation });
        }
      }
      callbacks.onReady(frame.snapshot.model.trim() || "auto");
      for (const prompt of pendingPrompts) sendPromptNow(prompt);
      return;
    }

    const parsed = frame.event;
    if (inlineReplayCursors?.delete(frame.cursor)) {
      if (inlineReplayCursors.size === 0) inlineReplayCursors = undefined;
      return;
    }
    if (parsed.type === "error" && frame.cursor === 0) {
      callbacks.onEvent(parsed);
      return;
    }
    if (inlineTranscriptFloor !== undefined && frame.cursor < inlineTranscriptFloor) {
      acknowledgePrompt(parsed);
      return;
    }
    callbacks.onCursorAdvance?.(frame.cursor + 1);
    acknowledgePrompt(parsed);
    callbacks.onEvent(parsed);
    if (replayEnd !== undefined && frame.cursor + 1 >= replayEnd.cursor) {
      const settled = frame.cursor + 1 === replayEnd.cursor ? replayEnd.settled : undefined;
      replayEnd = undefined;
      if (settled) callbacks.onEvent(settled);
    }
  };

  const closeListener: SocketListener = () => {
    if (!disposed) callbacks.onClosed();
  };

  function sendJson(payload: Record<string, unknown>) {
    if (!socket || socket.readyState !== OPEN_READY_STATE) return;
    socket.send(JSON.stringify(payload));
  }

  const sendCommand = (type: string) => () => sendJson({ type });

  function sendPromptNow(prompt: PendingPrompt) {
    sendJson({
      type: "prompt",
      text: prompt.text,
      clientMessageId: prompt.clientMessageId,
      ...(prompt.contentBlocks?.length ? { contentBlocks: prompt.contentBlocks } : {}),
    });
  }

  function rejectPrompt(message: string) {
    callbacks.onEvent({ type: "error", message });
    return "";
  }

  socket = platform.openSocket(
    sessionSocketUrl(handle, model, resumeCursor, callbacks.onSnapshot !== undefined),
  );
  socket.addEventListener("message", messageListener);
  socket.addEventListener("close", closeListener);
  void waitForSocketOpen(socket).then(
    () => {
      if (!disposed) callbacks.onOpen?.();
    },
    () => {
      if (!disposed) callbacks.onEvent({ type: "error", message: OPEN_FAILURE });
    },
  );

  return {
    sendPrompt(text, contentBlocks = [], existingClientMessageId) {
      const trimmed = text.trim();
      if (!trimmed && !contentBlocks.length) return "";
      const prompt: PendingPrompt = {
        text: trimmed,
        clientMessageId: existingClientMessageId?.trim() || newPromptId(),
        ...(contentBlocks.length ? { contentBlocks } : {}),
      };
      if (!frameFits(prompt)) return rejectPrompt(PROMPT_TOO_LONG);
      if (pendingPrompts.length >= MAX_QUEUED_PROMPTS) return rejectPrompt(QUEUE_FULL);
      pendingPrompts.push(prompt);
      writeOutbox(handle, pendingPrompts);
      if (ready) sendPromptNow(prompt);
      return prompt.clientMessageId;
    },
    withdrawQueuedPrompt(clientMessageId) {
      if (!clientMessageId) return;
      removeQueuedPrompt(clientMessageId);
      sendJson({ type: "prompt", text: "", clientMessageId, contentBlocks: [] });
    },
    sendCancel(keepQueue = false) {
      if (!keepQueue) {
        pendingPrompts.splice(0, pendingPrompts.length);
        writeOutbox(handle, pendingPrompts);
      }
      sendJson(keepQueue ? { type: "cancel", keepQueue: true } : { type: "cancel" });
    },
    sendClear() {
      pendingPrompts.splice(0, pendingPrompts.length);
      writeOutbox(handle, pendingPrompts);
      sendJson({ type: "clear" });
    },
    retryRestore: sendCommand("retry_restore"),
    startFresh: sendCommand("start_fresh"),
    restartAgent: sendCommand("restart"),
    setModel(nextModel) {
      sendJson({ type: "set_config_option", configId: "model", value: nextModel.trim() || "auto" });
    },
    setConfigOption(configId, value) {
      sendJson({ type: "set_config_option", configId, value });
    },
    respondPermission(requestId, approved, reason) {
      sendJson({ type: "permission", requestId, approved, ...(reason ? { reason } : {}) });
    },
    respondElicitation(requestId, action, content) {
      sendJson({ type: "elicitation", requestId, action, ...(action === "accept" && content ? { content } : {}) });
    },
    dispose() {
      disposed = true;
      socket?.removeEventListener("message", messageListener);
      socket?.removeEventListener("close", closeListener);
      try {
        socket?.close();
      } catch {
      }
      socket = undefined;
    },
  };
}
