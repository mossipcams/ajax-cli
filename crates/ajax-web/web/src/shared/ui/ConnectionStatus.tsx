import { useEffect, useRef, useState } from "react";
import { Button, Group, Text } from "@mantine/core";
import type { ConnectionState } from "@/shared/lib/types";

export const ERROR_HOLD_MS = 4000;

const HOLDABLE_ERROR_STATES: readonly ConnectionState[] = [
  "disconnected",
  "backend unreachable",
  "stale session",
];

interface Props {
  state: ConnectionState;
  detail?: string | null;
  healthHref?: string;
  onRetry?: () => void;
  onReload?: () => void;
  onCopyDiagnostics?: () => void;
  onSignIn?: () => void;
  holdErrors?: boolean;
}

export default function ConnectionStatus({
  state,
  detail = null,
  healthHref = "/api/health",
  onRetry,
  onReload,
  onCopyDiagnostics,
  onSignIn,
  holdErrors = false,
}: Props) {
  const isHoldableError = HOLDABLE_ERROR_STATES.includes(state);
  const [releasedFor, setReleasedFor] = useState<ConnectionState | null>(null);

  if (!isHoldableError && releasedFor !== null) {
    setReleasedFor(null);
  }

  const held = holdErrors && isHoldableError && releasedFor !== state;

  useEffect(() => {
    if (!held) return;
    const timer = setTimeout(() => setReleasedFor(state), ERROR_HOLD_MS);
    return () => clearTimeout(timer);
  }, [held, state]);

  const displayed: ConnectionState = held ? "reconnecting" : state;
  const label = detail ? `${displayed}: ${detail}` : displayed;
  const retryLatchRef = useRef(false);
  const reloadLatchRef = useRef(false);

  if (state === "sign-in expired") {
    return (
      <Group className="connection-status" gap="xs" data-testid="connection-status" data-state={displayed}>
        <Group className="connection-actions" gap={6} flex="1 1 100%" aria-label="Connection actions">
          <Button type="button" size="sm" h={44} variant="filled" color="ink" className="is-primary" onClick={() => onSignIn?.()}>
            Sign-in expired. Tap to sign in.
          </Button>
        </Group>
      </Group>
    );
  }

  return (
    <Group className="connection-status" gap="xs" data-testid="connection-status" data-state={displayed}>
      <Text span className="connection-label" size="xs" fw={600} c="danger">
        {label}
      </Text>
      <Group className="connection-actions" gap={6} flex="1 1 100%" aria-label="Connection actions">
        <Button
          type="button"
          size="xs"
          variant="filled"
          color="ink"
          className="is-primary"
          onClick={() => {
            if (retryLatchRef.current) return;
            retryLatchRef.current = true;
            onRetry?.();
            queueMicrotask(() => {
              retryLatchRef.current = false;
            });
          }}
        >
          Retry
        </Button>
        <Button
          type="button"
          size="xs"
          variant="default"
          onClick={() => {
            if (reloadLatchRef.current) return;
            reloadLatchRef.current = true;
            onReload?.();
            queueMicrotask(() => {
              reloadLatchRef.current = false;
            });
          }}
        >
          Reload
        </Button>
        {displayed === "stale session" && onSignIn ? (
          <Button type="button" size="xs" variant="default" onClick={() => onSignIn()}>
            Sign in
          </Button>
        ) : null}
        <Button type="button" size="xs" variant="default" onClick={() => onCopyDiagnostics?.()}>
          Copy diagnostics
        </Button>
        <Button component="a" size="xs" variant="default" href={healthHref} target="_blank" rel="noreferrer">
          Open health URL
        </Button>
      </Group>
    </Group>
  );
}
