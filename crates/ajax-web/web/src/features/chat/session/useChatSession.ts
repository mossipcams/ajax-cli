import {
  useCallback,
  useEffect,
  useReducer,
  useRef,
  useState,
  type MutableRefObject,
} from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import { clearSessionTransportState, type WebSessionTransport } from "./transport/public";
import type { LiveSessionConfigOption } from "@/shared/lib/liveSessionConfig";
import type { LiveAvailableCommand } from "@/shared/lib/liveSessionCommands";
import type { LivePromptCapabilities } from "@/shared/lib/liveSessionPromptCapabilities";
import type { PromptContentBlockWire } from "@/shared/lib/promptContent";
import { hasPromptContent } from "@/shared/lib/promptContent";
import {
  modelLiveOption,
  readLiveSelectCurrent,
} from "@/shared/lib/liveSessionConfig";
import { DEFAULT_SESSION_MODEL } from "@/features/task/public";
import { initialChatSessionReducerState, reduceChatSession } from "./reducer";
import type { ChatModelState, ChatSessionAction, ChatSessionView } from "./model";
import {
  connectionStateAllowsSend,
  initialConnectionState,
  useSessionConnection,
  type SessionConnectionState,
} from "./connection/public";

interface Options {
  handle: string | null;
  detail: BrowserTaskDetail | null;
  onMutated?: () => void;
  onConfigError?: (message: string) => void;
}

function modelFromOptions(options: LiveSessionConfigOption[] | undefined): string | undefined {
  if (!options?.length) return undefined;
  const model = modelLiveOption(options);
  return model ? readLiveSelectCurrent(model) : undefined;
}

export function useChatSession({ handle, detail, onMutated, onConfigError }: Options) {
  const [reducerState, dispatch] = useReducer(
    reduceChatSession,
    initialChatSessionReducerState,
  );
  const [connectionState, setConnectionState] = useState<SessionConnectionState>(initialConnectionState());
  const [everOpened, setEverOpened] = useState(false);
  const [activityAgeMs, setActivityAgeMs] = useState(0);
  const [restoreUnavailable, setRestoreUnavailable] = useState(false);
  const [startFailure, setStartFailure] = useState<string | null>(null);
  const [modelState, setModelState] = useState<ChatModelState>({
    confirmedModel: DEFAULT_SESSION_MODEL,
  });
  const view: ChatSessionView = {
    ...reducerState.view,
    model: modelState,
  };

  const transportRef = useRef<WebSessionTransport | undefined>(undefined);
  const connectionStateRef = useRef<SessionConnectionState>(initialConnectionState());
  const everOpenedRef = useRef(false);
  const detailRef = useRef(detail);
  const lastActivityAtRef = useRef(Date.now());
  const onConfigErrorRef = useRef(onConfigError);
  const startRetryRef = useRef<(() => void) | undefined>(undefined);
  onConfigErrorRef.current = onConfigError;

  const connected = connectionStateAllowsSend(connectionState);
  const agentStarting = connectionState === "starting";

  useEffect(() => {
    setModelState({ confirmedModel: DEFAULT_SESSION_MODEL });
  }, [handle]);

  detailRef.current = detail;
  connectionStateRef.current = connectionState;

  const markActivity = useCallback(() => {
    lastActivityAtRef.current = Date.now();
    setActivityAgeMs(0);
  }, []);

  const invalidateSession = useCallback(() => {
    if (handle) clearSessionTransportState(handle);
  }, [handle]);

  const applyHostSessionModel = useCallback((nextModel: string) => {
    const next = nextModel.trim() || DEFAULT_SESSION_MODEL;
    setModelState((prev) => ({ ...prev, confirmedModel: next }));
  }, []);

  const applyHostConfigOptions = useCallback((options: LiveSessionConfigOption[] | undefined) => {
    setModelState((prev) => {
      const next = modelFromOptions(options);
      const confirmedModel = next ?? prev.confirmedModel;
      return { ...prev, confirmedModel, configOptions: options };
    });
  }, []);

  const applyHostAvailableCommands = useCallback(
    (commands: LiveAvailableCommand[] | undefined) => {
      setModelState((prev) => ({ ...prev, availableCommands: commands }));
    },
    [],
  );

  const applyHostPromptCapabilities = useCallback(
    (capabilities: LivePromptCapabilities | undefined) => {
      setModelState((prev) => ({ ...prev, promptCapabilities: capabilities }));
    },
    [],
  );

  useSessionConnection({
    handle,
    dispatch: dispatch as (action: ChatSessionAction) => void,
    detailRef,
    transportRef,
    connectionStateRef,
    everOpenedRef,
    onActivity: markActivity,
    setConnectionState,
    setEverOpened,
    onSessionInvalidated: invalidateSession,
    onSessionModel: applyHostSessionModel,
    onSessionConfigOptions: applyHostConfigOptions,
    onSessionAvailableCommands: applyHostAvailableCommands,
    onSessionPromptCapabilities: applyHostPromptCapabilities,
    onSessionModelRejected: () => {},
    onConfigError: (message) => onConfigErrorRef.current?.(message),
    onRestoreFailure: () => setRestoreUnavailable(true),
    onRestoreResolved: () => setRestoreUnavailable(false),
    onStartFailure: (message) => setStartFailure(message ?? null),
    startRetryRef,
  });

  useEffect(() => {
    if (!view.turn.busy) return;
    const timer = window.setInterval(
      () => setActivityAgeMs(Date.now() - lastActivityAtRef.current),
      30_000,
    );
    return () => window.clearInterval(timer);
  }, [view.turn.busy]);

  const sendPrompt = useCallback(
    (
      text: string,
      contentBlocks: PromptContentBlockWire[] = [],
      clientMessageId?: string,
    ): string => {
      const trimmed = text.trim();
      if (!hasPromptContent(trimmed, contentBlocks) || !connected) return "";
      const id = transportRef.current?.sendPrompt(trimmed, contentBlocks, clientMessageId);
      if (!id) return "";
      if (!view.turn.busy) {
        markActivity();
        dispatch({ type: "prompt", text: trimmed, clientMessageId: id });
      }
      return id;
    },
    [connected, markActivity, view.turn.busy],
  );

  const withdrawQueuedPrompt = useCallback((clientMessageId: string) => {
    if (!clientMessageId || !connected) return;
    transportRef.current?.withdrawQueuedPrompt(clientMessageId);
    dispatch({ type: "withdraw_prompt", clientMessageId });
  }, [connected]);

  const showQueuedPrompt = useCallback((text: string, clientMessageId: string) => {
    const trimmed = text.trim();
    if (!trimmed || !clientMessageId) return;
    markActivity();
    dispatch({ type: "prompt", text: trimmed, clientMessageId });
  }, [markActivity]);

  const sendCancel = useCallback((keepQueue = false) => {
    transportRef.current?.sendCancel(keepQueue);
  }, []);

  const sendClear = useCallback(() => {
    transportRef.current?.sendClear();
  }, []);

  const retryRestore = useCallback(() => transportRef.current?.retryRestore(), []);
  const startFresh = useCallback(() => transportRef.current?.startFresh(), []);
  const retryStart = useCallback(() => {
    setStartFailure(null);
    startRetryRef.current?.();
  }, []);

  const restartAgent = useCallback(() => {
    if (!connected) return false;
    transportRef.current?.restartAgent();
    return true;
  }, [connected]);

  const applyConfigOption = useCallback((configId: string, value: string | boolean) => {
    transportRef.current?.setConfigOption(configId, value);
  }, []);

  const respondPermission = useCallback(
    (approved: boolean) => {
      const decision = view.permission.decision;
      if (!decision || !connected) return;
      transportRef.current?.respondPermission(decision.requestId, approved);
      dispatch({ type: "decided" });
    },
    [connected, view.permission.decision],
  );

  const respondElicitation = useCallback(
    (
      action: "accept" | "decline" | "cancel",
      content?: Record<string, string | number | boolean | string[]>,
    ) => {
      const decision = view.elicitation.decision;
      if (!decision || !connected) return;
      transportRef.current?.respondElicitation(decision.requestId, action, content);
      dispatch({ type: "elicitation_answered" });
    },
    [connected, view.elicitation.decision],
  );

  const handleMutated = useCallback(() => {
    if (handle) clearSessionTransportState(handle);
    onMutated?.();
  }, [handle, onMutated]);

  return {
    view,
    dispatch,
    connected,
    agentStarting,
    connectionState,
    everOpened,
    activityAgeMs,
    sessionModel: modelState.confirmedModel,
    sessionConfigOptions: modelState.configOptions,
    sessionAvailableCommands: modelState.availableCommands,
    sessionPromptCapabilities: modelState.promptCapabilities,
    transportRef: transportRef as MutableRefObject<WebSessionTransport | undefined>,
    sendPrompt,
    withdrawQueuedPrompt,
    showQueuedPrompt,
    sendCancel,
    sendClear,
    retryRestore,
    startFresh,
    restartAgent,
    restoreUnavailable,
    startFailure,
    retryStart,
    applyConfigOption,
    respondPermission,
    respondElicitation,
    onMutated: handleMutated,
  };
}
