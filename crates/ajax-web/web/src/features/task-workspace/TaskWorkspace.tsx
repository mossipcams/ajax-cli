import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import type { BrowserCockpitView, BrowserTaskDetail, RemoteResource, WebAction } from "@/shared/lib/types";
import {
  ChatSurface,
  clearComposerPresentationState,
  clearSessionOutbox,
  type ChatTaskAttention,
} from "@/features/chat/public";
import { ActionBar, TaskLoadError, registerDropComposerCleanup, visibleTaskActions } from "@/features/task/public";
import TaskTerminalView from "./TaskTerminalView";
import SwarmStrip from "./SwarmStrip";
import Skeleton from "@/shared/ui/Skeleton";
import { sessionHash, taskHash } from "@/shared/lib/routes";
import TaskDetailsSheet from "./TaskDetailsSheet";
import TaskWorkspaceHeader from "./TaskWorkspaceHeader";
import {
  clearTaskTerminalPreferred,
  writeTaskTerminalPreferred,
} from "./taskViewPreference";
import { resolveTaskWorkspaceHash, shouldRedirectSessionToTerminal } from "./taskWorkspaceRouting";

type TaskWorkspaceMode = "chat" | "terminal";

const SESSION_CONVERGE_MS = 1000;

const DELEGATES_SCROLL_ATTEMPTS = 12;

function scrollDelegatesIntoView(attempts = DELEGATES_SCROLL_ATTEMPTS): void {
  const target = document.querySelector<HTMLElement>('[data-testid="delegated-runs"]');
  if (target) {
    target.scrollIntoView({ block: "start" });
    return;
  }
  if (attempts <= 0) return;
  requestAnimationFrame(() => scrollDelegatesIntoView(attempts - 1));
}

interface TaskWorkspaceProps {
  handle: string;
  mode: TaskWorkspaceMode;
  detail: RemoteResource<BrowserTaskDetail>;
  orchestrationChat: boolean;
  onGo: (hash: string) => void;
  onBack: () => void;
  onOpenDiff: () => void;
  onCockpit?: (cockpit: BrowserCockpitView) => void;
  onResult?: (
    message: string,
    output: string | null | undefined,
    isError: boolean,
    options?: {
      onUndo?: () => void;
      onCommit?: () => void;
      pendingConfirm?: { action: WebAction; handle: string; interactionId: string };
    },
  ) => void;
  onMutated?: () => void;
  onDismiss?: () => void;
  onRetry?: () => void;
  pendingConfirmAction?: string | null;
  onCancelPendingConfirm?: () => void;
}

export default function TaskWorkspace({
  handle,
  mode,
  detail,
  orchestrationChat,
  onGo,
  onBack,
  onOpenDiff,
  onCockpit,
  onResult,
  onMutated,
  onDismiss,
  onRetry,
  pendingConfirmAction = null,
  onCancelPendingConfirm,
}: TaskWorkspaceProps) {
  const detailsPanelId = useId();
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [sessionBusy, setSessionBusy] = useState(false);
  const lastSessionBusyRef = useRef<boolean | null>(null);
  const clearSessionRef = useRef<(() => boolean) | null>(null);
  const restartAgentRef = useRef<(() => boolean) | null>(null);

  useEffect(() => {
    if (mode !== "chat") return;
    if (detail.status !== "ready" || !detail.data) return;
    if (!shouldRedirectSessionToTerminal(handle, detail.data)) return;
    onGo(taskHash(handle));
  }, [mode, handle, detail.status, detail.data, onGo]);

  const taskDetail = detail.data;
  const sessionConverging = mode === "chat" && sessionBusy && taskDetail?.status !== "running";

  function handleBack() {
    const parent = taskDetail?.parent_handle;
    if (parent) {
      window.location.hash = resolveTaskWorkspaceHash(parent, {
        orchestrationChat: true,
        sessionCapable: true,
      });
      return;
    }
    onBack();
  }

  useEffect(() => {
    if (!sessionConverging) return;
    const timer = setInterval(() => onMutated?.(), SESSION_CONVERGE_MS);
    return () => clearInterval(timer);
  }, [sessionConverging, onMutated]);

  useEffect(() => {
    registerDropComposerCleanup(clearComposerPresentationState);
    return () => registerDropComposerCleanup(null);
  }, []);

  useEffect(() => {
    if (pendingConfirmAction !== null) setDetailsOpen(false);
  }, [pendingConfirmAction]);

  const actions = taskDetail ? visibleTaskActions(taskDetail.actions) : [];
  const safeActions = actions.filter((action) => !action.destructive);

  const taskAttention: ChatTaskAttention | null = taskDetail
    ? { status: taskDetail.status, explanation: taskDetail.status_explanation }
    : null;

  function openDelegates() {
    setDetailsOpen(true);
    scrollDelegatesIntoView();
  }

  function handleDismiss() {
    clearComposerPresentationState(handle);
    onDismiss?.();
  }

  let headActions: ReactNode = null;
  if (mode === "chat" && taskDetail && safeActions.length) {
    headActions = (
      <div data-testid="session-head-actions">
        <ActionBar
          actions={safeActions}
          handle={taskDetail.qualified_handle ?? handle}
          onCockpit={onCockpit}
          onResult={onResult}
          onMutated={onMutated}
          onDismiss={handleDismiss}
          pendingConfirmAction={pendingConfirmAction}
          onCancelPendingConfirm={onCancelPendingConfirm}
        />
      </div>
    );
  }

  const detailsSheet =
    taskDetail ? (
      <TaskDetailsSheet
        open={detailsOpen}
        onOpenChange={setDetailsOpen}
        panelId={detailsPanelId}
        mode={mode}
        detail={taskDetail}
        orchestrationChat={orchestrationChat}
        harnessSwapDisabled={sessionBusy}
        onOpenDiff={onOpenDiff}
        onOpenTerminal={
          mode === "chat"
            ? () => {
                writeTaskTerminalPreferred(handle);
                onGo(taskHash(handle));
              }
            : undefined
        }
        onOpenChat={
          mode === "terminal"
            ? () => {
                clearTaskTerminalPreferred(handle);
                onGo(sessionHash(handle));
              }
            : undefined
        }
        onSwappedAgent={mode === "chat" ? () => clearSessionOutbox(handle) : undefined}
        onCockpit={onCockpit}
        onResult={onResult}
        onMutated={onMutated}
        onDismiss={handleDismiss}
        onClearSession={mode === "chat" ? () => clearSessionRef.current?.() ?? false : undefined}
        onRestartAgent={mode === "chat" ? () => restartAgentRef.current?.() ?? false : undefined}
        pendingConfirmAction={pendingConfirmAction}
        onCancelPendingConfirm={onCancelPendingConfirm}
      />
    ) : null;

  if (mode === "terminal" && detail.status === "loading") {
    return <Skeleton testid="task-skeleton" rows={6} />;
  }

  if (mode === "chat") {
    if (detail.status === "error" || (detail.status !== "loading" && !taskDetail)) {
      return (
        <TaskLoadError
          message={detail.error?.message ?? "Task not found"}
          onBack={handleBack}
          onRetry={() => onRetry?.()}
        />
      );
    }

    return (
      <>
        <ChatSurface
          handle={handle}
          detail={taskDetail}
          detailStatus={detail.status}
          onBack={handleBack}
          onOpenDiff={onOpenDiff}
          onMutated={onMutated}
          headActions={headActions}
          taskAttention={taskAttention}
          workspaceHeader={
            <>
              <TaskWorkspaceHeader
                detail={taskDetail}
                handle={handle}
                showStatusPill={false}
                onBack={handleBack}
                onOpenDetails={taskDetail ? () => setDetailsOpen(true) : undefined}
                detailsOpen={detailsOpen}
                detailsPanelId={detailsPanelId}
                detailsTestId="session-details"
              />
              <SwarmStrip handle={taskDetail?.qualified_handle ?? handle} onOpen={openDelegates} watch={sessionBusy} />
            </>
          }
          onSessionActivity={({ busy, clearSession, restartAgent }) => {
            clearSessionRef.current = clearSession ?? null;
            restartAgentRef.current = restartAgent ?? null;
            setSessionBusy(busy);
            const previousBusy = lastSessionBusyRef.current;
            lastSessionBusyRef.current = busy;
            if (previousBusy !== null && previousBusy !== busy) onMutated?.();
          }}
        />
        {detailsSheet}
      </>
    );
  }

  if (taskDetail) {
    return (
      <>
        <TaskTerminalView
          detail={taskDetail}
          onBack={handleBack}
          onOpenDiff={onOpenDiff}
          onCockpit={onCockpit}
          onResult={onResult}
          onMutated={onMutated}
          onDismiss={handleDismiss}
          onOpenDetails={() => setDetailsOpen(true)}
          detailsOpen={detailsOpen}
          detailsPanelId={detailsPanelId}
          pendingConfirmAction={pendingConfirmAction}
          onCancelPendingConfirm={onCancelPendingConfirm}
        />
        {detailsSheet}
      </>
    );
  }

  return (
    <TaskLoadError
      message={detail.error?.message ?? "Request failed"}
      onBack={onBack}
      onRetry={() => onRetry?.()}
    />
  );
}
