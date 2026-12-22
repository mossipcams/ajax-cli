import { useEffect, useRef, useState } from "react";
import type { BrowserCockpitView, BrowserTaskDetail, WebAction } from "@/shared/lib/types";
import { fetchTaskSandbox, setTaskSandbox, type TaskSandboxState } from "@/shared/lib/api";
import { useSheetDrag } from "@/shared/hooks/useSheetDrag";
import { useSheetExit } from "@/shared/hooks/useSheetExit";
import FullscreenLayer from "@/shared/ui/FullscreenLayer";
import { Sheet, SheetContent, SheetTitle } from "@/shared/ui/sheet";
import { Button } from "@/shared/ui/button";
import {
  ActionBar,
  HarnessSwap,
  TaskMetaDetails,
  visibleTaskActions,
} from "@/features/task/public";
import DelegatedRuns from "./DelegatedRuns";
import { resolveTaskWorkspaceHash, taskOffersOrchestrationChat } from "./taskWorkspaceRouting";

interface TaskDetailsSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  panelId: string;
  mode: "chat" | "terminal";
  detail: BrowserTaskDetail;
  orchestrationChat?: boolean;
  harnessSwapDisabled?: boolean;
  onOpenDiff?: () => void;
  onOpenTerminal?: () => void;
  onOpenChat?: () => void;
  onSwappedAgent?: () => void;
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
  onClearSession?: () => boolean;
  onRestartAgent?: () => boolean;
  pendingConfirmAction?: string | null;
  onCancelPendingConfirm?: () => void;
}

export default function TaskDetailsSheet({
  open,
  onOpenChange,
  panelId,
  mode,
  detail,
  orchestrationChat = false,
  harnessSwapDisabled = false,
  onOpenDiff,
  onOpenTerminal,
  onOpenChat,
  onSwappedAgent,
  onCockpit,
  onResult,
  onMutated,
  onDismiss,
  onClearSession,
  onRestartAgent,
  pendingConfirmAction = null,
  onCancelPendingConfirm,
}: TaskDetailsSheetProps) {
  const [freshSessionArmed, setFreshSessionArmed] = useState(false);
  const [restartAgentArmed, setRestartAgentArmed] = useState(false);
  const [sandbox, setSandbox] = useState<TaskSandboxState | null>(null);
  const [sandboxRestartPending, setSandboxRestartPending] = useState(false);
  const triggerRef = useRef<Element | null>(null);
  const { scrimRef, cardRef, requestClose: close } = useSheetExit(() => onOpenChange(false));
  const headerRef = useRef<HTMLDivElement>(null);
  useSheetDrag(headerRef, { onDismiss: close, target: cardRef, enabled: open });

  useEffect(() => {
    if (open) {
      triggerRef.current = document.activeElement;
      return;
    }
    const trigger = triggerRef.current;
    triggerRef.current = null;
    if (trigger && trigger.isConnected) {
      (trigger as HTMLElement).focus();
    }
    setFreshSessionArmed(false);
    setRestartAgentArmed(false);
  }, [open]);

  useEffect(() => {
    if (!open || mode !== "chat") return;
    let current = true;
    setSandbox(null);
    setSandboxRestartPending(false);
    fetchTaskSandbox(detail.qualified_handle)
      .then((state) => {
        if (current) setSandbox(state);
      })
      .catch(() => {
        if (current) setSandbox(null);
      });
    return () => {
      current = false;
    };
  }, [open, mode, detail.qualified_handle]);

  if (!open) return null;

  const isChildRun = Boolean(detail.parent_handle);
  const taskFailedToStart = detail.lifecycle === "Error";
  const harnessAgent = detail.agent.trim().toLowerCase();
  const handle = detail.qualified_handle;
  const actions = visibleTaskActions(detail.actions);
  const showAjaxChat =
    mode === "terminal" &&
    orchestrationChat &&
    taskOffersOrchestrationChat(detail) &&
    Boolean(onOpenChat);
  const showAjaxTerminal = mode === "chat" && Boolean(onOpenTerminal);

  async function changeSandbox(enabled: boolean) {
    if (!sandbox) return;
    const previous = sandbox;
    setSandbox({ ...sandbox, enabled });
    try {
      setSandbox(await setTaskSandbox(detail.qualified_handle, enabled));
      setSandboxRestartPending(true);
    } catch (error) {
      setSandbox(previous);
      onResult?.(error instanceof Error ? error.message : "Could not change sandbox", null, true);
    }
  }

  function requestFreshSession() {
    if (!freshSessionArmed) {
      setFreshSessionArmed(true);
      return;
    }
    setFreshSessionArmed(false);
    const sent = onClearSession ? onClearSession() : true;
    if (!sent) {
      onResult?.("Not connected. Try again once the session reconnects.", null, true);
    }
    close();
  }

  function handleHarnessSwapped() {
    onSwappedAgent?.();
    onMutated?.();
  }

  function requestRestartAgent() {
    if (!restartAgentArmed) {
      setRestartAgentArmed(true);
      return;
    }
    setRestartAgentArmed(false);
    const sent = onRestartAgent?.() ?? false;
    if (!sent) {
      onResult?.("Not connected. Try again once the session reconnects.", null, true);
    }
    close();
  }

  return (
    <FullscreenLayer zIndex={50}>
      <Sheet open onOpenChange={(next) => !next && close()}>
        <SheetContent asChild aria-describedby={undefined}>
          <div
            className="session-sheet-scrim"
            ref={scrimRef}
            onPointerDown={(event) => {
              if (event.target === event.currentTarget) close();
            }}
          >
            <div
              className="session-details-sheet"
              ref={cardRef}
              id={panelId}
              data-testid="task-details-sheet"
              role="dialog"
              aria-modal="true"
              aria-label="Task details"
            >
              <div className="session-sheet-header" ref={headerRef}>
                <SheetTitle asChild>
                  <h2>Task details</h2>
                </SheetTitle>
                <Button type="button" variant="secondary" className="session-sheet-close" onClick={close}>
                  Close
                </Button>
              </div>

              {mode === "chat" && !isChildRun ? (
                <div
                  className="session-sheet-tools session-sheet-tools-primary"
                  data-testid="session-primary-tools"
                >
                  {showAjaxTerminal ? (
                    <Button
                      type="button"
                      variant="secondary"
                      data-testid="session-ajax-terminal"
                      onClick={() => {
                        close();
                        onOpenTerminal?.();
                      }}
                    >
                      Ajax terminal
                    </Button>
                  ) : null}
                  {onOpenDiff ? (
                    <Button
                      type="button"
                      variant="secondary"
                      onClick={() => {
                        close();
                        onOpenDiff();
                      }}
                    >
                      Show diff
                    </Button>
                  ) : null}
                  {taskFailedToStart ? (
                    <p className="sheet-note" data-testid="session-failed-start-note">
                      This task failed to start. Drop it and start again.
                    </p>
                  ) : (
                    <>
                      <Button
                        type="button"
                        variant="secondary"
                        data-testid="session-restart-agent"
                        onClick={requestRestartAgent}
                      >
                        {restartAgentArmed ? "Confirm restart agent" : "Restart agent"}
                      </Button>
                      <Button
                        type="button"
                        variant="secondary"
                        data-testid="session-fresh-session"
                        onClick={requestFreshSession}
                      >
                        {freshSessionArmed ? "Confirm fresh session" : "Fresh session"}
                      </Button>
                    </>
                  )}
                  {sandbox ? (
                    <div>
                      <label className="settings-toggle" htmlFor="task-sandbox-toggle">
                        <input
                          id="task-sandbox-toggle"
                          data-testid="task-sandbox-toggle"
                          type="checkbox"
                          checked={sandbox.enabled}
                          disabled={sandbox.lockedByEnv}
                          onChange={(event) => void changeSandbox(event.target.checked)}
                        />
                        Docker sandbox
                      </label>
                      {sandbox.lockedByEnv ? (
                        <p className="sheet-note" data-testid="task-sandbox-env-note">
                          Sandbox is off for every task (AJAX_SANDBOX=off)
                        </p>
                      ) : sandboxRestartPending ? (
                        <p className="sheet-note" data-testid="task-sandbox-restart-hint">
                          Restart agent to apply
                        </p>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              ) : null}

              {showAjaxChat ? (
                <div
                  className="session-sheet-tools session-sheet-tools-primary"
                  data-testid="task-primary-tools"
                >
                  <Button
                    type="button"
                    variant="secondary"
                    data-testid="task-ajax-chat"
                    onClick={() => {
                      close();
                      onOpenChat?.();
                    }}
                  >
                    Ajax chat
                  </Button>
                </div>
              ) : null}

              <div className="session-details-body" data-testid="session-details-body">
                {mode === "chat" ? (
                  <header className="session-task-identity" data-testid="session-task-identity">
                    <h3 className="session-task-title">
                      {detail.title || detail.qualified_handle}
                    </h3>
                    <p className="session-task-handle">{detail.qualified_handle}</p>
                    <p className="session-task-branch">{detail.branch}</p>
                  </header>
                ) : null}

                {detail.parent_handle ? (
                  <div className="session-delegated-by" data-testid="session-delegated-by">
                    <span className="field-label">Delegated by</span>
                    <a
                      className="session-delegated-by-link"
                      href={resolveTaskWorkspaceHash(detail.parent_handle, {
                        orchestrationChat: true,
                        sessionCapable: true,
                      })}
                    >
                      {detail.parent_handle}
                    </a>
                  </div>
                ) : null}

                {detail.runtime_observation_error ? (
                  <p className="session-sheet-warning" data-testid="session-observation-error">
                    Observation error: {detail.runtime_observation_error}
                  </p>
                ) : null}

                {mode === "chat" && !isChildRun && detail.agent ? (
                  <HarnessSwap
                    handle={handle}
                    currentAgent={harnessAgent}
                    disabled={harnessSwapDisabled}
                    onSwapped={handleHarnessSwapped}
                  />
                ) : null}

                {!detail.parent_handle ? (
                  <DelegatedRuns handle={detail.qualified_handle} />
                ) : null}

                <TaskMetaDetails
                  detail={detail}
                  embedded
                  hideBranch={mode === "chat"}
                  onResult={onResult}
                />

                {mode === "chat" && actions.length ? (
                  <div
                    className="session-sheet-actions session-sheet-actions-muted"
                    data-testid="session-quick-actions"
                  >
                    <ActionBar
                      actions={actions}
                      handle={handle}
                      onCockpit={onCockpit}
                      onResult={onResult}
                      onMutated={onMutated}
                      onDismiss={onDismiss}
                      pendingConfirmAction={pendingConfirmAction}
                      onCancelPendingConfirm={onCancelPendingConfirm}
                    />
                  </div>
                ) : null}
              </div>
            </div>
          </div>
        </SheetContent>
      </Sheet>
    </FullscreenLayer>
  );
}
