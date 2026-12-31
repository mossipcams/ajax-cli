import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { Button } from "konsta/react";
import type { BrowserCockpitView, WebAction } from "@/shared/lib/types";
import {
  beginInteraction,
  endTapToFeedback,
  endTapToOperationComplete,
} from "@/shared/lib/telemetry";
import { buildActionConfirmMessage, type DropConfirmGit } from "./actionConfirmMessage";
import { runTaskAction, type TaskMutationCallbacks } from "./taskMutations";
import { useTaskOperationMutation } from "./useTaskOperationMutation";

export type PendingConfirmRequest = {
  action: WebAction;
  handle: string;
  interactionId: string;
};

interface Props {
  actions: WebAction[];
  handle: string;
  onCockpit?: (cockpit: BrowserCockpitView) => void;
  onResult?: (
    message: string,
    output: string | null | undefined,
    isError: boolean,
    options?: {
      onUndo?: () => void;
      onCommit?: () => void;
      pendingConfirm?: PendingConfirmRequest;
    },
  ) => void;
  onMutated?: () => void;
  onDismiss?: () => void;
  pendingConfirmAction?: string | null;
  onCancelPendingConfirm?: () => void;
  git?: DropConfirmGit;
  compact?: boolean;
}

const REMEDIATION = new Set([
  "fix-ci",
  "resolve-merge-conflicts",
  "create-pr",
  "merge-pr",
]);

const actionRowStyle: CSSProperties = {
  display: "flex",
  flexWrap: "wrap",
  gap: "8px",
};

function actionClassName(
  action: WebAction,
  index: number,
  runningAction: string | null,
): string {
  const classes = ["action"];
  if (index === 0 && !action.destructive) classes.push("primary");
  if (runningAction === action.action) classes.push("is-running");
  if (REMEDIATION.has(action.action)) classes.push("remediation-action");
  return classes.join(" ");
}

function actionButtonProps(action: WebAction, index: number, runningAction: string | null, compact: boolean) {
  const baseClassName = actionClassName(action, index, runningAction);
  if (compact) {
    return {
      small: true,
      rounded: true,
      tonal: true,
      className: `${baseClassName} overflow-visible w-auto shrink-0 px-3.5 after:absolute after:-inset-x-1 after:-inset-y-2.5 after:content-['']`,
      colors: { tonalBgIos: "bg-(--tone-bg)", tonalTextIos: "text-(--tone)" },
    };
  }
  const className = `${baseClassName} min-h-11 w-auto px-4`;
  if (action.destructive) {
    return {
      rounded: true,
      tonal: true,
      className,
      colors: { tonalBgIos: "bg-danger/15 active:bg-danger/25", tonalTextIos: "text-danger" },
    };
  }
  if (REMEDIATION.has(action.action)) {
    if (index === 0) {
      return {
        rounded: true,
        className,
        colors: { fillBgIos: "bg-warn active:bg-warn/80", fillTextIos: "text-paper" },
      };
    }
    return {
      rounded: true,
      tonal: true,
      className,
      colors: { tonalBgIos: "bg-warn/15", tonalTextIos: "text-warn" },
    };
  }
  if (index === 0) {
    return {
      rounded: true,
      className,
      colors: { fillBgIos: "bg-ink active:bg-ink-soft", fillTextIos: "text-paper" },
    };
  }
  return {
    rounded: true,
    tonal: true,
    className,
    colors: { tonalBgIos: "bg-ink/10 active:bg-ink/20", tonalTextIos: "text-ink" },
  };
}

export default function ActionBar({
  actions,
  handle,
  onCockpit,
  onResult,
  onMutated,
  onDismiss,
  pendingConfirmAction = null,
  onCancelPendingConfirm,
  git = null,
  compact = false,
}: Props) {
  const [runningAction, setRunningAction] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const interactionRef = useRef<string | null>(null);
  const executeOperation = useTaskOperationMutation();
  const clickLatchRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (interactionRef.current) {
        endTapToOperationComplete(interactionRef.current, {
          ok: false,
          error_kind: "unmount",
        });
        interactionRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    if (pendingConfirmAction === null) clickLatchRef.current = false;
  }, [pendingConfirmAction]);

  const mutationCallbacks = useCallback(
    (): TaskMutationCallbacks => ({
      onCockpit,
      onResult,
      onMutated,
      onDismiss,
      isMounted: () => mountedRef.current,
    }),
    [onCockpit, onDismiss, onMutated, onResult],
  );

  const label = (action: WebAction): string => {
    if (runningAction === action.action) return `${action.label} …`;
    return action.label;
  };

  const run = async (action: WebAction, confirmed: boolean) => {
    if (mountedRef.current) setRunningAction(action.action);
    const interactionId = interactionRef.current;
    try {
      await runTaskAction(action, handle, confirmed, interactionId, mutationCallbacks(), executeOperation);
      if (interactionId) interactionRef.current = null;
    } finally {
      clickLatchRef.current = false;
      if (mountedRef.current) setRunningAction(null);
    }
  };

  const handleClick = (action: WebAction) => {
    if (runningAction) return;
    if (pendingConfirmAction !== null) {
      if (action.action !== pendingConfirmAction) onCancelPendingConfirm?.();
      return;
    }
    if (clickLatchRef.current) return;
    const needsConfirm = action.destructive || action.confirmation_required;
    if (needsConfirm) {
      clickLatchRef.current = true;
      const interactionId = beginInteraction(action.action);
      endTapToFeedback(interactionId, "confirm");
      onResult?.(buildActionConfirmMessage(action, handle, git), null, false, {
        pendingConfirm: { action, handle, interactionId },
      });
      return;
    }
    clickLatchRef.current = true;
    const interactionId = beginInteraction(action.action);
    interactionRef.current = interactionId;
    void run(action, false);
  };

  return (
    <div className="action-row" style={actionRowStyle}>
      {actions.map((action, index) => (
        <Button
          key={action.action}
          type="button"
          inline
          {...actionButtonProps(action, index, runningAction, compact)}
          data-action={action.action}
          data-task={handle}
          {...(action.destructive ? { "data-destructive": "true" } : {})}
          disabled={runningAction !== null && runningAction !== action.action}
          onClick={() => handleClick(action)}
        >
          {label(action)}
        </Button>
      ))}
    </div>
  );
}
