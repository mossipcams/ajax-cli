import { useEffect, useRef, type ComponentProps, type ReactNode, type RefObject } from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import { toolCount, useChatSession, type ConversationItem } from "./session/public";
import { useHistoryWindow } from "./conversation/useHistoryWindow";
import { useEarlierHistory } from "./conversation/useEarlierHistory";
import { Conversation } from "./conversation/public";
import ChatLiveHead from "./status/ChatLiveHead";
import ChatModelPresentation from "./model/ChatModelPresentation";
import { useSessionModelNotice, useSessionModelSheet } from "./model/notice";
import { PermissionPanel } from "./permissions/public";
import { ElicitationPanel } from "./elicitation/public";
import { useSwipePageTransition } from "@/shared/hooks/useSwipePageTransition";
import { ChatScroller, ChatScrollThread, useChatScroller } from "./scrolling/public";
import { attachComposerKeyboardDismiss } from "./scrolling/composerBlur";
import {
  ChatComposer,
  ChatTranscriptTail,
  ComposerProvider,
} from "./composer/public";
import { useComposerContext, useComposerStopping } from "./composer/useComposer";
import type { LiveSessionConfigOption } from "@/shared/lib/liveSessionConfig";
import type { ChatTaskAttention } from "./status/public";

const CHAT_TRANSCRIPT_TEXT_SELECTOR =
  ".session-said, .session-reply, .session-note-text, .session-thread-empty";

function SessionLiveHead(props: Omit<ComponentProps<typeof ChatLiveHead>, "onStop">) {
  const stopping = useComposerStopping();
  const { handleHeadStop } = useComposerContext();
  return <ChatLiveHead {...props} stopping={stopping} onStop={handleHeadStop} />;
}

function FilteredTranscript({ items, busy, handle }: { items: ConversationItem[]; busy: boolean; handle: string }) {
  const { queuedClientMessageId } = useComposerContext();
  const visible = queuedClientMessageId
    ? items.filter(
        (item) =>
          !(
            item.kind === "prose" &&
            item.role === "user" &&
            (item.clientMessageId === queuedClientMessageId || item.id === `u:${queuedClientMessageId}`)
          ),
      )
    : items;
  return <Conversation items={visible} busy={busy} handle={handle} />;
}

function isChatTranscriptTextTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  return Boolean(target.closest(CHAT_TRANSCRIPT_TEXT_SELECTOR));
}

function hasActiveChatTranscriptTextSelection(): boolean {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return false;
  const anchor = selection.anchorNode;
  if (!anchor) return false;
  const element = anchor instanceof Element ? anchor : anchor.parentElement;
  if (!element) return false;
  return Boolean(element.closest(CHAT_TRANSCRIPT_TEXT_SELECTOR));
}

function shouldIgnoreChatTranscriptSwipeTarget(target: EventTarget | null): boolean {
  if (!isChatTranscriptTextTarget(target)) return false;
  return hasActiveChatTranscriptTextSelection();
}

interface Props {
  handle: string | null;
  detail: BrowserTaskDetail | null;
  detailStatus: "loading" | "ready" | "stale" | "error";
  onBack?: () => void;
  onOpenDiff?: () => void;
  onMutated?: () => void;
  headActions?: ReactNode;
  taskAttention?: ChatTaskAttention | null;
  workspaceHeader?: ReactNode;
  onSessionActivity?: (activity: {
    model: string;
    busy: boolean;
    sessionConfigOptions?: LiveSessionConfigOption[];
    clearSession?: () => boolean;
    restartAgent?: () => boolean;
  }) => void;
}

function ChatSessionBody({
  handle,
  detail,
  workspaceHeader,
  headActions,
  taskAttention,
  view,
  connected,
  failed,
  everOpened,
  agentStarting,
  activityAgeMs,
  sendPrompt,
  withdrawQueuedPrompt,
  showQueuedPrompt,
  sendCancel,
  sendClear,
  retryRestore,
  startFresh,
  restoreUnavailable,
  startFailure,
  retryStart,
  applyConfigOption,
  respondPermission,
  respondElicitation,
  composerRef,
  composerClearRef,
  notice,
  dismissNotice,
  modelSheetOpen,
  setModelSheetOpen,
  visibleItems,
}: {
  handle: string;
  detail: BrowserTaskDetail | null;
  workspaceHeader: ReactNode;
  headActions: ReactNode;
  taskAttention: ChatTaskAttention | null;
  view: ReturnType<typeof useChatSession>["view"];
  connected: boolean;
  failed: boolean;
  everOpened: boolean;
  agentStarting: boolean;
  activityAgeMs: number;
  sendPrompt: ReturnType<typeof useChatSession>["sendPrompt"];
  withdrawQueuedPrompt: ReturnType<typeof useChatSession>["withdrawQueuedPrompt"];
  showQueuedPrompt: ReturnType<typeof useChatSession>["showQueuedPrompt"];
  sendCancel: ReturnType<typeof useChatSession>["sendCancel"];
  sendClear: ReturnType<typeof useChatSession>["sendClear"];
  retryRestore: ReturnType<typeof useChatSession>["retryRestore"];
  startFresh: ReturnType<typeof useChatSession>["startFresh"];
  restoreUnavailable: boolean;
  startFailure: string | null;
  retryStart: ReturnType<typeof useChatSession>["retryStart"];
  applyConfigOption: ReturnType<typeof useChatSession>["applyConfigOption"];
  respondPermission: ReturnType<typeof useChatSession>["respondPermission"];
  respondElicitation: ReturnType<typeof useChatSession>["respondElicitation"];
  composerRef: React.RefObject<HTMLTextAreaElement | null>;
  composerClearRef: RefObject<(() => boolean) | null>;
  notice: string | null;
  dismissNotice: () => void;
  modelSheetOpen: boolean;
  setModelSheetOpen: (open: boolean) => void;
  visibleItems: ConversationItem[];
}) {
  const { surfaceStyle, scrollToLatest } = useChatScroller();
  const { confirmedModel, configOptions, availableCommands, promptCapabilities } = view.model;
  const promptingEnabled = !view.promptsBlocked;

  return (
    <>
      <div
        className="session-chat-surface"
        data-testid="session-chat-surface"
        style={surfaceStyle}
      >
        {workspaceHeader}
        <ComposerProvider
          handle={handle}
          connected={connected}
          failed={failed}
          promptingEnabled={promptingEnabled}
          busy={view.turn.busy}
          turnEndRevision={view.turnEndRevision}
          everOpened={everOpened}
          agentStarting={agentStarting}
          conversation={view.conversation}
          conversationRevision={view.revision}
          availableCommands={availableCommands}
          promptCapabilities={promptCapabilities}
          composerRef={composerRef}
          clearRef={composerClearRef}
          scrollToLatest={scrollToLatest}
          sendPrompt={sendPrompt}
          withdrawQueuedPrompt={withdrawQueuedPrompt}
          showQueuedPrompt={showQueuedPrompt}
          sendCancel={sendCancel}
          sendClear={sendClear}
        >
          <SessionLiveHead
            view={view}
            taskAttention={taskAttention}
            activityAgeMs={activityAgeMs}
            connected={connected}
            failed={failed}
            starting={agentStarting}
            permission={
              view.elicitation.decision ? (
                <ElicitationPanel
                  decision={view.elicitation.decision}
                  connected={connected}
                  onAccept={(content) => respondElicitation("accept", content)}
                  onDecline={() => respondElicitation("decline")}
                  onCancel={() => respondElicitation("cancel")}
                />
              ) : view.permission.decision ? (
                <PermissionPanel
                  decision={view.permission.decision}
                  connected={connected}
                  onApprove={() => respondPermission(true)}
                  onReject={() => respondPermission(false)}
                />
              ) : null
            }
            actions={headActions}
          />

          {restoreUnavailable ? (
            <div className="session-restore-recovery" role="alert">
              <p>Couldn’t restore the agent session.</p>
              <div className="session-restore-actions">
                <button type="button" className="action" onClick={retryRestore}>Retry</button>
                <button type="button" className="action" onClick={startFresh}>Start fresh</button>
              </div>
            </div>
          ) : null}

          {failed ? (
            <div className="session-restore-recovery is-stacked" role="alert">
              {startFailure ? (
                <>
                  <p className="session-start-failed-title">The agent couldn&apos;t start.</p>
                  <p className="session-start-failed-error">{startFailure}</p>
                </>
              ) : null}
              <div className="session-restore-actions">
                <button type="button" className="action" onClick={retryStart}>Retry</button>
              </div>
            </div>
          ) : null}

          <ChatScrollThread>
            <ChatTranscriptTail
              itemCount={view.conversation.length}
              conversation={<FilteredTranscript items={visibleItems} busy={view.turn.busy} handle={handle} />}
            />
          </ChatScrollThread>

          <ChatModelPresentation
            handle={handle}
            agent={detail?.agent}
            connected={connected}
            confirmedModel={confirmedModel}
            configOptions={configOptions}
            notice={notice}
            dismissNotice={dismissNotice}
            modelSheetOpen={modelSheetOpen}
            setModelSheetOpen={setModelSheetOpen}
            onApply={applyConfigOption}
            renderComposer={({ notice: noticeSlot, modelControl }) => (
              <ChatComposer
                notice={noticeSlot}
                modelControl={modelControl}
                transcriptError={view.transcriptError}
              />
            )}
          />
        </ComposerProvider>
      </div>
    </>
  );
}

function ChatSessionScroll({
  handle,
  detailStatus,
  view,
  dispatch,
  composerRef,
  ...bodyProps
}: Omit<ComponentProps<typeof ChatSessionBody>, "visibleItems"> & {
  handle: string;
  detailStatus: Props["detailStatus"];
  dispatch: ReturnType<typeof useChatSession>["dispatch"];
  view: ReturnType<typeof useChatSession>["view"];
  composerRef: React.RefObject<HTMLTextAreaElement | null>;
}) {
  const sessionKey = `${handle}:${detailStatus === "loading"}`;
  const historyWindow = useHistoryWindow(view.conversation, sessionKey, view.serverHistory?.from);
  const earlierHistory = useEarlierHistory({
    handle,
    serverHistory: view.serverHistory,
    hasEarlierLocally: historyWindow.hasEarlier,
    revealEarlier: historyWindow.revealEarlier,
    dispatch,
  });

  return (
    <ChatScroller
      revision={view.revision}
      sessionKey={sessionKey}
      composerRef={composerRef}
      activityCount={toolCount(view.conversation)}
      historyScroll={{
        hasEarlier: earlierHistory.hasEarlier,
        revealEarlier: earlierHistory.loadEarlier,
        windowGeneration: historyWindow.windowGeneration,
      }}
      earlierError={earlierHistory.error}
    >
      <ChatSessionBody {...bodyProps} handle={handle} view={view} composerRef={composerRef} visibleItems={historyWindow.visibleItems} />
    </ChatScroller>
  );
}

export default function ChatSurface({
  handle,
  detail,
  detailStatus,
  onBack,
  onMutated,
  headActions = null,
  taskAttention = null,
  workspaceHeader = null,
  onSessionActivity,
}: Props) {
  const rootRef = useRef<HTMLElement | null>(null);
  const onBackRef = useRef(onBack);
  onBackRef.current = onBack;
  const { swiping, style } = useSwipePageTransition(rootRef, {
    onRight: () => onBackRef.current?.(),
    shouldIgnoreTarget: shouldIgnoreChatTranscriptSwipeTarget,
  });
  const composerRef = useRef<HTMLTextAreaElement | null>(null);
  const composerClearRef = useRef<(() => boolean) | null>(null);
  const { notice, showNotice, dismissNotice } = useSessionModelNotice();
  const { modelSheetOpen, setModelSheetOpen } = useSessionModelSheet();

  const {
    view,
    dispatch,
    connected,
    connectionState,
    everOpened,
    agentStarting,
    activityAgeMs,
    sessionModel,
    sessionConfigOptions,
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
  } = useChatSession({ handle, detail, onMutated, onConfigError: showNotice });
  const failed = connectionState === "failed";

  useEffect(() => {
    onSessionActivity?.({
      model: sessionModel,
      busy: view.turn.busy,
      sessionConfigOptions,
      clearSession: () => composerClearRef.current?.() ?? false,
      restartAgent,
    });
  }, [sessionModel, sessionConfigOptions, view.turn.busy, restartAgent, onSessionActivity]);

  useEffect(() => {
    if (!handle) return;
    const root = rootRef.current;
    if (!root) return;
    return attachComposerKeyboardDismiss(root, composerRef);
  }, [handle]);

  if (!handle) return null;

  return (
    <section
      ref={rootRef}
      className={`session-page session-chat${swiping ? " is-diff-swiping" : ""}`}
      data-testid="session-chat"
      data-handle={handle}
      style={style}
    >
      <ChatSessionScroll
        handle={handle}
        detailStatus={detailStatus}
        view={view}
        dispatch={dispatch}
        detail={detail}
        workspaceHeader={workspaceHeader}
        headActions={headActions}
        taskAttention={taskAttention}
        connected={connected}
        failed={failed}
        everOpened={everOpened}
        agentStarting={agentStarting}
        activityAgeMs={activityAgeMs}
        sendPrompt={sendPrompt}
        withdrawQueuedPrompt={withdrawQueuedPrompt}
        showQueuedPrompt={showQueuedPrompt}
        sendCancel={sendCancel}
        sendClear={sendClear}
        retryRestore={retryRestore}
        startFresh={startFresh}
        restoreUnavailable={restoreUnavailable}
        startFailure={startFailure}
        retryStart={retryStart}
        applyConfigOption={applyConfigOption}
        respondPermission={respondPermission}
        respondElicitation={respondElicitation}
        composerRef={composerRef}
        composerClearRef={composerClearRef}
        notice={notice}
        dismissNotice={dismissNotice}
        modelSheetOpen={modelSheetOpen}
        setModelSheetOpen={setModelSheetOpen}
      />
    </section>
  );
}
