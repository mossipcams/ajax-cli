import { useCallback, useEffect, useRef, useState } from "react";
import { ActionIcon, Button, Group, Menu, type ButtonProps } from "@mantine/core";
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
  menu?: boolean;
}

const REMEDIATION = new Set([
  "fix-ci",
  "resolve-merge-conflicts",
  "create-pr",
  "merge-pr",
]);

function actionButtonProps(action: WebAction, index: number, compact = false): ButtonProps {
  if (compact) {
    return { size: "compact-sm", variant: "default", fw: 500 };
  }
  if (action.destructive) {
    return { size: "sm", variant: "light", color: "var(--danger)" };
  }
  if (REMEDIATION.has(action.action) && index === 0) {
    return { size: "sm", variant: "filled", color: "warn" };
  }
  if (REMEDIATION.has(action.action)) {
    return { size: "sm", variant: "light", color: "var(--warn)" };
  }
  if (index === 0) {
    return { size: "sm", variant: "filled", color: "ink" };
  }
  return { size: "sm", variant: "default" };
}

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
  menu = false,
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

  if (menu) {
    return (
      <Menu position="bottom-end" width={180}>
        <Menu.Target>
          <ActionIcon className="action-menu" variant="subtle" color="var(--ink-soft)" size={28} aria-label="More actions">
            <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
              <circle cx="5" cy="12" r="1.75" />
              <circle cx="12" cy="12" r="1.75" />
              <circle cx="19" cy="12" r="1.75" />
            </svg>
          </ActionIcon>
        </Menu.Target>
        <Menu.Dropdown
          onClick={(event) => event.stopPropagation()}
          onKeyDown={(event) => event.stopPropagation()}
        >
          {actions.map((action) => (
            <Menu.Item
              key={action.action}
              h={44}
              color={action.destructive ? "var(--danger)" : undefined}
              data-action={action.action}
              data-task={handle}
              disabled={runningAction !== null}
              onClick={() => handleClick(action)}
            >
              {label(action)}
            </Menu.Item>
          ))}
        </Menu.Dropdown>
      </Menu>
    );
  }

  return (
    <Group gap="xs" className="action-row">
      {actions.map((action, index) => (
        <Button
          key={action.action}
          type="button"
          {...actionButtonProps(action, index, compact)}
          className={actionClassName(action, index, runningAction)}
          data-action={action.action}
          data-task={handle}
          {...(action.destructive ? { "data-destructive": "true" } : {})}
          disabled={runningAction !== null && runningAction !== action.action}
          onClick={() => handleClick(action)}
        >
          {label(action)}
        </Button>
      ))}
    </Group>
  );
}
