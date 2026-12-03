import { useEffect, useId, useState } from "react";
import type { BrowserCockpitView, BrowserTaskDetail, RemoteResource, WebAction } from "@/shared/lib/types";
import { ChatSurface } from "@/features/chat/public";
import { TaskLoadError } from "@/features/task/public";
import Skeleton from "@/shared/ui/Skeleton";
import { detailSessionCapable, resolveTaskWorkspaceHash, TaskDetailsSheet } from "@/features/task-workspace/public";
import { taskDiffHash } from "@/shared/lib/routes";
import { TaskBrowserView } from "@/features/browser/public";

interface TaskBrowserRouteProps {
  handle: string;
  orchestrationChat: boolean;
  cockpit: BrowserCockpitView | null | undefined;
  detail: RemoteResource<BrowserTaskDetail>;
  reload: () => void;
  outletClassName?: string;
  onGo: (hash: string) => void;
  onGoBack: (hash: string) => void;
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
  onDismiss?: () => void;
  pendingConfirmAction?: string | null;
  onCancelPendingConfirm?: () => void;
}

export default function TaskBrowserRoute({
  handle,
  orchestrationChat,
  cockpit,
  detail,
  reload,
  outletClassName,
  onGo,
  onGoBack,
  onCockpit,
  onResult,
  onDismiss,
  pendingConfirmAction = null,
  onCancelPendingConfirm,
}: TaskBrowserRouteProps) {
  const detailsPanelId = useId();
  const [detailsOpen, setDetailsOpen] = useState(false);

  useEffect(() => {
    if (pendingConfirmAction !== null) setDetailsOpen(false);
  }, [pendingConfirmAction]);

  const taskDetail = detail.data;
  const onBackToTask = () =>
    onGoBack(
      resolveTaskWorkspaceHash(handle, {
        orchestrationChat,
        sessionCapable: detailSessionCapable(taskDetail, handle, cockpit),
      }),
    );

  if (detail.status === "loading") {
    return (
      <section data-outlet="browser" data-testid="outlet-browser" data-handle={handle}>
        <Skeleton testid="task-skeleton" rows={6} />
      </section>
    );
  }

  if (!taskDetail) {
    return (
      <section data-outlet="browser" data-testid="outlet-browser" data-handle={handle}>
        <TaskLoadError
          message={detail.error?.message ?? "Request failed"}
          onBack={onBackToTask}
          onRetry={reload}
        />
      </section>
    );
  }

  return (
    <section
      className={outletClassName || undefined}
      data-outlet="browser"
      data-testid="outlet-browser"
      data-handle={handle}
    >
      <TaskBrowserView
        detail={taskDetail}
        chat={
          <ChatSurface
            handle={handle}
            detail={taskDetail}
            detailStatus={detail.status}
            onMutated={reload}
          />
        }
        onBack={onBackToTask}
        onOpenDetails={() => setDetailsOpen(true)}
        detailsOpen={detailsOpen}
        detailsPanelId={detailsPanelId}
      />
      <TaskDetailsSheet
        open={detailsOpen}
        onOpenChange={setDetailsOpen}
        panelId={detailsPanelId}
        mode="terminal"
        detail={taskDetail}
        orchestrationChat={orchestrationChat}
        onOpenDiff={() => onGo(taskDiffHash(handle))}
        onCockpit={onCockpit}
        onResult={onResult}
        onMutated={reload}
        onDismiss={onDismiss}
        pendingConfirmAction={pendingConfirmAction}
        onCancelPendingConfirm={onCancelPendingConfirm}
      />
    </section>
  );
}