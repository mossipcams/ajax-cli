import { useEffect, type MutableRefObject, type RefObject } from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import type { LiveSessionConfigOption } from "@/shared/lib/liveSessionConfig";
import type { LiveAvailableCommand } from "@/shared/lib/liveSessionCommands";
import type { LivePromptCapabilities } from "@/shared/lib/liveSessionPromptCapabilities";
import {
  connectWebSessionTransport,
  MessageBuffer,
  OPEN_FAILURE,
  type SessionSnapshot,
  type WebSessionServerEvent,
  type WebSessionTransport,
} from "../transport/public";
import { explainOpenFailure } from "../errors";
import type { ChatSessionAction, ChatSessionEvent } from "../model";
import { projectWireEvent } from "../projectWireInput";
import {
  MAX_HANDSHAKE_ATTEMPTS,
  RECONNECT_BASE_MS,
  RECONNECT_MAX_MS,
} from "../../sessionChatSeed";
import { isSessionModelChangeFailure, isSessionConfigChangeFailure } from "../../model/public";
import type { SessionConnectionState } from "./connectionState";

export const OPEN_TIMEOUT_MS = 10_000;
export const WAKE_REOPEN_MS = 30_000;

const STABLE_CONNECTION_MS = 5000;

type Dispatch = (action: ChatSessionAction) => void;

type ForwardedTranscriptState = { transcriptError?: string; promptsBlocked: boolean };

function sameTranscriptState(
  next: ForwardedTranscriptState,
  forwarded: ForwardedTranscriptState,
): boolean {
  return (
    next.transcriptError === forwarded.transcriptError &&
    next.promptsBlocked === forwarded.promptsBlocked
  );
}

function dispatchWireEvent(dispatch: Dispatch, event: WebSessionServerEvent): void {
  const projected = projectWireEvent(event);
  if (projected) dispatch({ type: "event", event: projected });
}

interface Options {
  handle: string | null;
  dispatch: Dispatch;
  detailRef: RefObject<BrowserTaskDetail | null>;
  transportRef: MutableRefObject<WebSessionTransport | undefined>;
  connectionStateRef: MutableRefObject<SessionConnectionState>;
  everOpenedRef: MutableRefObject<boolean>;
  onActivity: () => void;
  setConnectionState: (state: SessionConnectionState) => void;
  setEverOpened: (everOpened: boolean) => void;
  onSessionInvalidated?: () => void;
  onSessionModel?: (model: string) => void;
  onSessionConfigOptions?: (options: LiveSessionConfigOption[] | undefined) => void;
  onSessionAvailableCommands?: (commands: LiveAvailableCommand[] | undefined) => void;
  onSessionPromptCapabilities?: (capabilities: LivePromptCapabilities | undefined) => void;
  onSessionModelRejected?: () => void;
  onConfigError?: (message: string) => void;
  onRestoreFailure?: () => void;
  onRestoreResolved?: () => void;
}

export function useSessionConnection({
  handle,
  dispatch,
  detailRef,
  transportRef,
  connectionStateRef,
  everOpenedRef,
  onActivity,
  setConnectionState,
  setEverOpened,
  onSessionInvalidated,
  onSessionModel,
  onSessionConfigOptions,
  onSessionAvailableCommands,
  onSessionPromptCapabilities,
  onSessionModelRejected,
  onConfigError,
  onRestoreFailure,
  onRestoreResolved,
}: Options): void {
  useEffect(() => {
    if (!handle) return;
    let disposed = false;
    let handshakeAttempts = 0;
    let reconnectAttempts = 0;
    let reconnecting = false;
    let openFailed = false;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let openTimer: ReturnType<typeof setTimeout> | undefined;
    let hiddenAt: number | undefined;
    let stableTimer: ReturnType<typeof setTimeout> | undefined;
    let buffer: MessageBuffer | undefined;
    let nextToReadCursor: number | undefined;
    let forwardedTranscript: ForwardedTranscriptState = { promptsBlocked: false };
    everOpenedRef.current = false;
    setEverOpened(false);

    const setState = (state: SessionConnectionState) => {
      connectionStateRef.current = state;
      setConnectionState(state);
    };

    const clearOpenTimer = () => {
      if (openTimer) clearTimeout(openTimer);
      openTimer = undefined;
    };

    const clearStableTimer = () => {
      if (stableTimer) clearTimeout(stableTimer);
      stableTimer = undefined;
    };

    const scheduleReconnect = () => {
      if (disposed || !reconnecting) return;
      setState("waiting");
      const immediateAfterOpen =
        everOpenedRef.current && document.visibilityState === "visible" && reconnectAttempts === 0;
      const delay = immediateAfterOpen
        ? 0
        : Math.min(RECONNECT_BASE_MS * 2 ** reconnectAttempts, RECONNECT_MAX_MS);
      reconnectAttempts += 1;
      if (retryTimer) clearTimeout(retryTimer);
      retryTimer = setTimeout(() => {
        if (disposed || !reconnecting) return;
        if (document.visibilityState !== "visible") return;
        open();
      }, delay);
    };
    const handleClosed = () => {
      if (disposed) return;
      clearStableTimer();
      reconnecting = true;
      if (!everOpenedRef.current) {
        if (openFailed && taskCannotStart()) {
          failHandshake();
          return;
        }
        handshakeAttempts += 1;
        if (handshakeAttempts > MAX_HANDSHAKE_ATTEMPTS) {
          failHandshake();
          return;
        }
      }
      scheduleReconnect();
    };

    const taskCannotStart = () =>
      detailRef.current?.status === "error" || detailRef.current?.session_capable === false;

    const failHandshake = () => {
      reconnecting = false;
      setState("failed");
      onSessionInvalidated?.();
      if (openFailed) return;
      dispatchWireEvent(dispatch, {
        type: "error",
        message: "Lost the session connection. Reopen the task to try again.",
      });
    };

    const normalizeEvent = (event: WebSessionServerEvent): WebSessionServerEvent => {
      onActivity();
      if (event.type === "error" && /ACP restore unavailable/i.test(event.message)) {
        onRestoreFailure?.();
      }
      if (event.type === "error" && isSessionModelChangeFailure(event.message)) {
        onSessionModelRejected?.();
      }
      if (event.type === "error" && isSessionConfigChangeFailure(event.message)) {
        onConfigError?.(event.message);
      }
      if (event.type === "error" && event.message === OPEN_FAILURE) {
        openFailed = true;
        return { type: "error", message: explainOpenFailure(detailRef.current) };
      }
      return event;
    };

    const applySnapshot = (snapshot: SessionSnapshot) => {
      onSessionModel?.(snapshot.model);
      onSessionConfigOptions?.(snapshot.sessionConfigOptions);
      onSessionAvailableCommands?.(snapshot.availableCommands);
      onSessionPromptCapabilities?.(snapshot.promptCapabilities);
      const transcript: ForwardedTranscriptState = {
        transcriptError: snapshot.transcriptError,
        promptsBlocked: snapshot.promptsBlocked === true,
      };
      if (snapshot.transcript === undefined) {
        if (!sameTranscriptState(transcript, forwardedTranscript)) {
          forwardedTranscript = transcript;
          dispatch({ type: "event", event: { type: "transcript_snapshot", ...transcript } });
        }
        return;
      }

      const ready: WebSessionServerEvent = {
        type: "ready",
        model: snapshot.model,
        busy: snapshot.turnState === "busy",
        reset: snapshot.reset,
      };
      const projected: ChatSessionEvent[] = [
        ready,
        ...snapshot.transcript.map(({ event }) => event),
        { ...ready, reset: false },
      ].flatMap((event) => {
        const next = projectWireEvent(normalizeEvent(event));
        return next ? [next] : [];
      });
      if (
        transcript.transcriptError !== undefined ||
        transcript.promptsBlocked ||
        !sameTranscriptState(transcript, forwardedTranscript)
      ) {
        projected.push({ type: "transcript_snapshot", ...transcript });
        forwardedTranscript = transcript;
      }
      if (
        typeof snapshot.transcriptFrom === "number" &&
        typeof snapshot.transcriptFloor === "number"
      ) {
        projected.push({
          type: "history_bounds",
          from: snapshot.transcriptFrom,
          floor: snapshot.transcriptFloor,
        });
      }
      dispatch({ type: "events", events: projected });
    };

    const open = () => {
      clearStableTimer();
      setState("connecting");
      transportRef.current?.dispose();
      transportRef.current = undefined;
      buffer?.flushAll();
      buffer = new MessageBuffer((event) => dispatchWireEvent(dispatch, event));
      let openSignal = false;
      const signalOpen = () => {
        openSignal = true;
        clearOpenTimer();
      };
      const transport = connectWebSessionTransport(
        handle,
        {
          onOpen: () => {
            signalOpen();
          },
          onCursorAdvance: (cursor) => {
            nextToReadCursor = cursor;
          },
          onSnapshot: (snapshot) => {
            signalOpen();
            applySnapshot(snapshot);
          },
          onReady: (nextModel) => {
            signalOpen();
            buffer?.flushAll();
            handshakeAttempts = 0;
            clearStableTimer();
            stableTimer = setTimeout(() => {
              stableTimer = undefined;
              reconnectAttempts = 0;
            }, STABLE_CONNECTION_MS);
            everOpenedRef.current = true;
            setEverOpened(true);
            reconnecting = false;
            onSessionModel?.(nextModel);
            onRestoreResolved?.();
            setState("connected");
          },
          onAgentPending: () => {
            signalOpen();
            setState("starting");
          },
          onEvent: (event) => {
            signalOpen();
            buffer?.push(normalizeEvent(event));
          },
          onClosed: () => {
            signalOpen();
            handleClosed();
          },
        },
        undefined,
        undefined,
        nextToReadCursor,
      );
      transportRef.current = transport;
      if (openSignal) return;
      openTimer = setTimeout(() => {
        openTimer = undefined;
        if (disposed || transportRef.current !== transport) return;
        transportRef.current?.dispose();
        transportRef.current = undefined;
        handleClosed();
      }, OPEN_TIMEOUT_MS);
    };

    const onVisibility = () => {
      if (document.visibilityState === "hidden") {
        hiddenAt = Date.now();
        return;
      }
      const hiddenFor = hiddenAt === undefined ? 0 : Date.now() - hiddenAt;
      hiddenAt = undefined;
      if (reconnecting) {
        if (retryTimer) {
          clearTimeout(retryTimer);
          retryTimer = undefined;
        }
        reconnectAttempts = 0;
        open();
        return;
      }
      if (
        hiddenFor >= WAKE_REOPEN_MS &&
        (connectionStateRef.current === "connected" || connectionStateRef.current === "starting")
      ) {
        reconnectAttempts = 0;
        open();
      }
    };

    document.addEventListener("visibilitychange", onVisibility);
    open();
    return () => {
      disposed = true;
      reconnecting = false;
      document.removeEventListener("visibilitychange", onVisibility);
      if (retryTimer) clearTimeout(retryTimer);
      clearOpenTimer();
      clearStableTimer();
      buffer?.dispose();
      buffer = undefined;
      transportRef.current?.dispose();
      transportRef.current = undefined;
      setState("disposed");
    };
  }, [handle]);
}
