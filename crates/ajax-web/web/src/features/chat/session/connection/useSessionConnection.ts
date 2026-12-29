import { useEffect, type MutableRefObject, type RefObject } from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import type { LiveSessionConfigOption } from "@/shared/lib/liveSessionConfig";
import type { LiveAvailableCommand } from "@/shared/lib/liveSessionCommands";
import type { LivePromptCapabilities } from "@/shared/lib/liveSessionPromptCapabilities";
import { connectWebSessionTransport, MessageBuffer, OPEN_FAILURE } from "../transport/public";
import type {
  SessionSnapshot,
  WebSessionServerEvent,
  WebSessionTransport,
} from "../transport/public";
import { explainOpenFailure } from "../errors";
import type { ChatSessionAction, ChatSessionEvent } from "../model";
import { projectWireEvent } from "../projectWireInput";
import { MAX_HANDSHAKE_ATTEMPTS, RECONNECT_BASE_MS, RECONNECT_MAX_MS } from "../../sessionChatSeed";
import { isSessionModelChangeFailure, isSessionConfigChangeFailure } from "../../model/public";
import type { SessionConnectionState } from "./connectionState";

export const OPEN_TIMEOUT_MS = 10_000;
export const WAKE_REOPEN_MS = 30_000;

const STABLE_CONNECTION_MS = 5000;

type Dispatch = (action: ChatSessionAction) => void;

type ForwardedTranscriptState = { transcriptError?: string; promptsBlocked: boolean };

const sameTranscriptState = (next: ForwardedTranscriptState, forwarded: ForwardedTranscriptState) =>
  next.transcriptError === forwarded.transcriptError &&
  next.promptsBlocked === forwarded.promptsBlocked;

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
  onStartFailure?: (message: string | undefined) => void;
  startRetryRef?: MutableRefObject<(() => void) | undefined>;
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
  onStartFailure,
  startRetryRef,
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
    let pendingStartError: string | undefined;
    everOpenedRef.current = false;
    setEverOpened(false);

    const setState = (state: SessionConnectionState) => {
      connectionStateRef.current = state;
      setConnectionState(state);
    };

    const clearOpenTimer = () => {
      clearTimeout(openTimer);
      openTimer = undefined;
    };

    const clearStableTimer = () => {
      clearTimeout(stableTimer);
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
        if (openFailed && taskCannotStart()) return failHandshake();
        handshakeAttempts += 1;
        if (handshakeAttempts > MAX_HANDSHAKE_ATTEMPTS) return failHandshake();
      }
      scheduleReconnect();
    };

    const taskCannotStart = () =>
      detailRef.current?.status === "error" || detailRef.current?.session_capable === false;

    const failHandshake = () => {
      reconnecting = false;
      setState("failed");
      onSessionInvalidated?.();
      if (pendingStartError !== undefined) {
        onStartFailure?.(pendingStartError);
        return;
      }
      if (openFailed) {
        dispatchWireEvent(dispatch, {
          type: "error",
          message: explainOpenFailure(detailRef.current),
        });
      } else {
        dispatchWireEvent(dispatch, {
          type: "error",
          message: "Lost the session connection. Reopen the task to try again.",
        });
      }
      onStartFailure?.(undefined);
    };

    const normalizeEvent = (event: WebSessionServerEvent, live = false): WebSessionServerEvent | undefined => {
      onActivity();
      if (event.type !== "error") return event;
      if (/ACP restore unavailable/i.test(event.message)) onRestoreFailure?.();
      if (isSessionModelChangeFailure(event.message)) onSessionModelRejected?.();
      if (isSessionConfigChangeFailure(event.message)) onConfigError?.(event.message);
      if (event.message !== OPEN_FAILURE) {
        if (live && !everOpenedRef.current) {
          pendingStartError ??= event.message;
          return undefined;
        }
        return event;
      }
      openFailed = true;
      return undefined;
    };

    const applySnapshot = (snapshot: SessionSnapshot) => {
      openFailed = false;
      pendingStartError = undefined;
      onSessionModel?.(snapshot.model);
      onSessionConfigOptions?.(snapshot.sessionConfigOptions);
      onSessionAvailableCommands?.(snapshot.availableCommands);
      onSessionPromptCapabilities?.(snapshot.promptCapabilities);
      const { model, turnState, reset, transcriptError, promptsBlocked } = snapshot;
      const transcript: ForwardedTranscriptState = {
        transcriptError,
        promptsBlocked: promptsBlocked === true,
      };
      const transcriptChanged = !sameTranscriptState(transcript, forwardedTranscript);
      if (snapshot.transcript === undefined) {
        if (!transcriptChanged) return;
        forwardedTranscript = transcript;
        dispatch({ type: "event", event: { type: "transcript_snapshot", ...transcript } });
        return;
      }

      const ready: WebSessionServerEvent = { type: "ready", model, busy: turnState === "busy", reset };
      const projected: ChatSessionEvent[] = [
        ready,
        ...snapshot.transcript.map(({ event }) => event),
        { ...ready, reset: false },
      ].flatMap((event) => {
        const normalized = normalizeEvent(event);
        const next = normalized ? projectWireEvent(normalized) : undefined;
        return next ? [next] : [];
      });
      if (transcriptError !== undefined || promptsBlocked === true || transcriptChanged) {
        projected.push({ type: "transcript_snapshot", ...transcript });
        forwardedTranscript = transcript;
      }
      const { transcriptFrom, transcriptFloor } = snapshot;
      if (typeof transcriptFrom === "number" && typeof transcriptFloor === "number") {
        projected.push({ type: "history_bounds", from: transcriptFrom, floor: transcriptFloor });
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
          onOpen: signalOpen,
          onCursorAdvance: (cursor) => {
            nextToReadCursor = cursor;
          },
          onSnapshot: (snapshot) => {
            signalOpen();
            applySnapshot(snapshot);
          },
          onReady: (nextModel) => {
            openFailed = false;
            pendingStartError = undefined;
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
            const normalized = normalizeEvent(event, true);
            if (normalized) buffer?.push(normalized);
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
        if (retryTimer) clearTimeout(retryTimer);
        retryTimer = undefined;
      } else {
        const state = connectionStateRef.current;
        if (hiddenFor < WAKE_REOPEN_MS) return;
        if (state !== "connected" && state !== "starting") return;
      }
      reconnectAttempts = 0;
      open();
    };

    document.addEventListener("visibilitychange", onVisibility);
    const retryStart = () => {
      if (disposed) return;
      pendingStartError = undefined;
      openFailed = false;
      handshakeAttempts = 0;
      reconnectAttempts = 0;
      reconnecting = false;
      if (retryTimer) clearTimeout(retryTimer);
      retryTimer = undefined;
      open();
    };
    if (startRetryRef) startRetryRef.current = retryStart;
    open();
    return () => {
      if (startRetryRef && startRetryRef.current === retryStart) startRetryRef.current = undefined;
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
