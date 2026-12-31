import { useEffect, useRef, useState } from "react";
import { Button } from "konsta/react";
import type { ConnectionState } from "@/shared/lib/types";

export const ERROR_HOLD_MS = 4000;

const FILL_COLORS = {
  fillBgIos: "bg-ink active:bg-ink-soft",
  fillTextIos: "text-paper",
} as const;

const TONAL_COLORS = {
  tonalBgIos: "bg-ink/10 active:bg-ink/20",
  tonalTextIos: "text-ink",
} as const;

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
      <div className="connection-status" data-testid="connection-status" data-state={displayed}>
        <div className="connection-actions" aria-label="Connection actions">
          <Button
            inline
            small
            rounded
            type="button"
            className="is-primary min-h-11"
            onClick={() => onSignIn?.()}
            colors={FILL_COLORS}
          >
            Sign-in expired. Tap to sign in.
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="connection-status" data-testid="connection-status" data-state={displayed}>
      <span className="connection-label">{label}</span>
      <div className="connection-actions" aria-label="Connection actions">
        <Button
          inline
          small
          rounded
          type="button"
          className="is-primary"
          onClick={() => {
            if (retryLatchRef.current) return;
            retryLatchRef.current = true;
            onRetry?.();
            queueMicrotask(() => {
              retryLatchRef.current = false;
            });
          }}
          colors={FILL_COLORS}
        >
          Retry
        </Button>
        <Button
          inline
          small
          rounded
          tonal
          type="button"
          onClick={() => {
            if (reloadLatchRef.current) return;
            reloadLatchRef.current = true;
            onReload?.();
            queueMicrotask(() => {
              reloadLatchRef.current = false;
            });
          }}
          colors={TONAL_COLORS}
        >
          Reload
        </Button>
        {displayed === "stale session" && onSignIn ? (
          <Button
            inline
            small
            rounded
            tonal
            type="button"
            onClick={() => onSignIn()}
            colors={TONAL_COLORS}
          >
            Sign in
          </Button>
        ) : null}
        <Button
          inline
          small
          rounded
          tonal
          type="button"
          onClick={() => onCopyDiagnostics?.()}
          colors={TONAL_COLORS}
        >
          Copy diagnostics
        </Button>
        <Button
          inline
          small
          rounded
          tonal
          href={healthHref}
          {...{ target: "_blank", rel: "noreferrer" }}
          role="link"
          colors={TONAL_COLORS}
        >
          Open health URL
        </Button>
      </div>
    </div>
  );
}
